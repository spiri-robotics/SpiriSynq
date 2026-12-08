//! The bridge as the browser binding drives it: JSON in, JSON out, over a real zenoh link to a
//! native node. The unit tests inside `src/bridge.rs` cover what can be built without a peer;
//! these cover the calls a page actually makes.

mod common;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value as Json, json};
use spirisynq_core::{CallOptions, ObjectOptions, Sample};
use spirisynq_web::bridge::Bridge;

/// `common::BATTERY` as JSON: what a page registers with `add_type`.
const SCHEMA: &str = r#"{
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "x-spirisynq-schema": 3,
    "$id": "urn:pypi:spiri-robot:1.0:spirirobot.Battery",
    "properties": {
        "voltage": {"type": "number"},
        "image": {"type": "string", "x-yaml-tag": "!!binary", "x-skip-rehydrate": true},
        "@video": {"type": "string", "x-yaml-tag": "!!binary"}
    },
    "x-remote-methods": {
        "set_limit": {
            "parameters": {"type": "object", "properties": {"percent": {"type": "integer"}}},
            "returns": {"type": "integer"}
        },
        "write": {
            "x-key": "write/data/{path}",
            "parameters": {"type": "object", "properties": {"path": {"type": "string"}}},
            "returns": {}
        }
    }
}"#;

/// A bridge over a TCP wire, pumped by hand as a page's event loop would be.
struct Page {
    bridge: Bridge,
    wire: Wire,
    /// Notices that came while another one was waited for.
    pending: VecDeque<String>,
}

impl Page {
    fn connect(address: &str) -> Page {
        let wire = Wire::connect(address);
        let mut zid = [0u8; 16];
        zid[..8].copy_from_slice(
            &(std::process::id() as u64 ^ wire.now().as_nanos() as u64 ^ 0x5b00).to_le_bytes(),
        );
        zid[8] = 2;
        let mut page = Page {
            bridge: Bridge::new(&zid, 3, 0.0).expect("a bridge starts"),
            wire,
            pending: VecDeque::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !page.bridge.connected() {
            assert!(
                Instant::now() < deadline,
                "no handshake: {:?}",
                page.bridge.closed()
            );
            page.pump();
        }
        page
    }

    /// The clock the bridge runs on: milliseconds since the wire connected.
    fn now(&self) -> f64 {
        self.wire.now().as_secs_f64() * 1000.0
    }

    fn pump(&mut self) {
        while let Some(batch) = self.bridge.poll_output() {
            self.wire.send(&batch);
        }
        for batch in self.wire.receive() {
            let now = self.now();
            self.bridge.receive(&batch, now);
        }
        let now = self.now();
        self.bridge.tick(now);
        while let Some(batch) = self.bridge.poll_output() {
            self.wire.send(&batch);
        }
    }

    /// The next notice: one a previous wait passed over first.
    fn next_notice(&mut self) -> Option<String> {
        self.pending
            .pop_front()
            .or_else(|| self.bridge.poll_notice())
    }

    /// Pump until a notice that `want` accepts comes, for up to five seconds. The notices it
    /// passes over stay in line for the next wait.
    fn wait_notice(&mut self, want: impl Fn(&Json) -> bool) -> Json {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen: Vec<String> = Vec::new();
        loop {
            let mut passed: Vec<String> = Vec::new();
            while let Some(text) = self.next_notice() {
                let got: Json = serde_json::from_str(&text).expect("a notice is JSON");
                if want(&got) {
                    self.pending = passed.into();
                    return got;
                }
                seen.push(got.to_string());
                passed.push(text);
            }
            self.pending = passed.into();
            assert!(Instant::now() < deadline, "no notice in time, saw {seen:?}");
            self.pump();
        }
    }

    fn notices(&mut self) -> Vec<Json> {
        let until = Instant::now() + Duration::from_millis(300);
        let mut out = Vec::new();
        while Instant::now() < until {
            self.pump();
            while let Some(text) = self.bridge.poll_notice() {
                out.push(serde_json::from_str(&text).expect("a notice is JSON"));
            }
        }
        out
    }

    /// A mirror of `topic`, rehydrated.
    fn mirror(&mut self, topic: &str, options: &str) -> u32 {
        let mirror = self
            .bridge
            .create_mirror(topic, 1, options, self.now())
            .expect("a mirror opens");
        let notice = self.wait_notice(|n| n["kind"] == "rehydrated");
        assert_eq!(notice["complete"], json!(true), "{notice}");
        mirror
    }
}

/// A native owner of `robot/battery` at 12.5 V.
/// The same owner, with `write` answering as a raw method: its core hands the query over untouched.
fn raw_owner(node: &spirisynq_zenoh::Node) -> spirisynq_core::ObjectId {
    node.with(|s| {
        let options = ObjectOptions {
            raw_methods: vec!["write".into()],
            ..ObjectOptions::default()
        };
        let owner = s.create_owner("robot/battery", battery(), options)?;
        s.set_field(owner, "voltage", v("12.5"))?;
        Ok::<_, spirisynq_core::Error>(owner)
    })
    .unwrap()
}

fn native_owner(node: &spirisynq_zenoh::Node) -> spirisynq_core::ObjectId {
    node.with(|s| {
        let owner = s.create_owner("robot/battery", battery(), ObjectOptions::default())?;
        s.set_field(owner, "voltage", v("12.5"))?;
        Ok::<_, spirisynq_core::Error>(owner)
    })
    .unwrap()
}

#[test]
fn a_mirror_reads_and_writes_the_owner_s_fields() {
    let (node, address) = native();
    let owner = native_owner(&node);
    let mut page = Page::connect(&address);
    assert_eq!(page.bridge.add_type(SCHEMA), Ok(1));
    // Every option key reads: priority by name, the flags, raw methods, rehydrate.
    let mirror = page.mirror(
        "robot/battery",
        r#"{"fields": {"image": {"priority": "data_low", "reliable": true}}, "rawMethods": ["set_limit"]}"#,
    );

    // The owner's value arrives as the core fetched it. A page stores a value that came over the
    // wire with set_field_local: that keeps the core's copy without putting the value out again.
    let notice = page.wait_notice(|n| n["kind"] == "incoming" && n["path"] == "voltage");
    assert_eq!(
        notice,
        json!({"kind": "incoming", "object": 1, "path": "voltage", "origin": "rehydrate", "value": 12.5})
    );
    let stored = json!({ "value": notice["value"] }).to_string();
    page.bridge
        .set_field_local(mirror, "voltage", &stored, page.now())
        .expect("the value is kept");
    assert!(
        !page
            .bridge
            .set_field_local(mirror, "voltage", &stored, page.now())
            .expect("kept again"),
        "the same value changes nothing"
    );
    let held: Json = serde_json::from_str(&page.bridge.field(mirror, "voltage").unwrap()).unwrap();
    assert_eq!(held, json!({"value": 12.5}));
    assert_eq!(page.bridge.field(mirror, "image"), Ok("null".into()));
    assert!(page.bridge.alive(mirror).expect("the mirror answers"));

    // A value the owner publishes arrives as the owner's.
    node.with(|s| s.set_field(owner, "voltage", v("13.0")))
        .unwrap();
    let notice = page.wait_notice(|n| n["kind"] == "incoming" && n["origin"] == "owner");
    assert_eq!(notice["value"], 13.0);

    // A write from the page is an ordinary write: the other processes apply it in arrival order.
    assert!(
        page.bridge
            .set_field(mirror, "voltage", r#"{"value": 11.5}"#, page.now())
            .expect("the write goes")
    );
    let origin = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Incoming { path, origin, .. } if path == "voltage" => Some(origin),
            _ => None,
        })
    });
    assert_eq!(origin, Origin::Write);
    let held: Json = serde_json::from_str(&page.bridge.field(mirror, "voltage").unwrap()).unwrap();
    assert_eq!(held, json!({"value": 11.5}));

    // Bytes cross marked, and read back as bytes.
    node.with(|s| s.set_field(owner, "image", v("!!binary \"AAEC\"")))
        .unwrap();
    let notice = page.wait_notice(|n| n["kind"] == "incoming" && n["path"] == "image");
    assert_eq!(notice["value"], "AAEC");
    // The mark is the path inside the value: the whole value is bytes.
    assert_eq!(notice["marks"], json!({"bytes": [[]]}));

    // The owner closes: the liveliness token the mirror follows goes away with it. The page saw
    // the token appear when it connected, so only its going away counts here.
    node.with(|s| s.close(owner)).unwrap();
    let alive = page.wait_notice(|n| n["kind"] == "alive" && n["alive"] == false);
    assert_eq!(alive["object"], mirror);
    assert!(!page.bridge.alive(mirror).unwrap());
}

#[test]
fn a_raw_field_crosses_as_a_sample() {
    let (node, address) = native();
    let owner = native_owner(&node);
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    let raw = spirisynq_core::FieldOptions {
        raw: true,
        ..Default::default()
    };
    let options = ObjectOptions {
        fields: vec![("image".into(), raw)],
        ..Default::default()
    };
    let mirror = node
        .with(|s| s.create_mirror("robot/battery", battery(), options))
        .unwrap();
    let web = page.mirror("robot/battery", r#"{"fields": {"image": {"raw": true}}}"#);

    let sample = Sample {
        attachment: Some(vec![7u8, 8].into()),
        ..Sample::new(vec![1u8, 2, 3], "image/png")
    };
    node.with(|s| s.send_raw(owner, "image", sample)).unwrap();
    let notice = page.wait_notice(|n| n["kind"] == "incoming" && n["path"] == "image");
    assert_eq!(
        notice["raw"],
        json!({"payload": "AQID", "encoding": "image/png", "attachment": "Bwg="})
    );

    // The page sends a raw sample of its own, with no attachment. It is a mirror: the sample
    // travels to the other mirror the same way any write does.
    page.bridge
        .send_raw(
            web,
            "image",
            b"abc",
            "my/encoding",
            None,
            None,
            None,
            page.now(),
        )
        .unwrap();
    // The sample the page sent, not the one the owner sent a moment before.
    let data = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Incoming {
                object, path, data, ..
            } if object == mirror && path == "image" => {
                let mine = matches!(&data, Data::Raw(sample) if sample.encoding == "my/encoding");
                mine.then_some(data)
            }
            _ => None,
        })
    });
    assert_eq!(
        data,
        Data::Raw(Sample::new(vec![b'a', b'b', b'c'], "my/encoding"))
    );

    // The same with this sample's own QoS: background and reliable, for this value alone. What
    // arrives is the same shape - the settings change how it travels, not what it carries.
    page.bridge
        .send_raw(
            web,
            "image",
            b"de",
            "my/encoding",
            None,
            Some("background"),
            Some(true),
            page.now(),
        )
        .unwrap();
    let data = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Incoming {
                object, path, data, ..
            } if object == mirror && path == "image" => {
                let mine = matches!(&data, Data::Raw(sample) if sample.payload.bytes().to_vec() == vec![b'd', b'e']);
                mine.then_some(data)
            }
            _ => None,
        })
    });
    assert_eq!(
        data,
        Data::Raw(Sample::new(vec![b'd', b'e'], "my/encoding"))
    );
}

#[test]
fn the_page_calls_a_native_owner() {
    let (node, address) = native();
    native_owner(&node);
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    let mirror = page.mirror("robot/battery", "{}");

    // A call with options: a timeout and selector parameters.
    let request = page
        .bridge
        .call(
            mirror,
            "set_limit",
            r#"{"value": {"percent": 80}}"#,
            r#"{"timeout": 5000}"#,
            page.now(),
        )
        .expect("the call goes out");
    let call = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
    });
    assert_eq!(
        (call.method.as_str(), call.args.clone()),
        ("set_limit", v("{percent: 80}"))
    );
    node.with(|s| {
        s.reply(call.query, &v("80"))?;
        s.finish(call.query)
    })
    .unwrap();
    let reply = page.wait_notice(|n| n["kind"] == "reply");
    assert_eq!(
        reply,
        json!({"kind": "reply", "request": request, "ok": {"value": 80}})
    );
    let ended = page.wait_notice(|n| n["kind"] == "ended");
    assert_eq!(ended["end"], "done");

    // A method that answers with an error ends the call as failed.
    let failing = page
        .bridge
        .call(
            mirror,
            "set_limit",
            r#"{"value": {"percent": 200}}"#,
            "{}",
            page.now(),
        )
        .expect("the call goes out");
    let call = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
    });
    node.with(|s| s.reply_error(call.query, "ValueError", "too high"))
        .unwrap();
    let reply = page.wait_notice(|n| n["kind"] == "reply" && n["request"] == json!(failing));
    assert_eq!(
        reply["error"],
        json!({"kind": "ValueError", "message": "too high"})
    );
    let ended = page.wait_notice(|n| n["kind"] == "ended" && n["request"] == json!(failing));
    assert_eq!(ended["end"], "failed");

    // A call nobody answers is cut short.
    let slow = page
        .bridge
        .call(mirror, "set_limit", "{}", r#"{"timeout": 200}"#, page.now())
        .expect("the call goes out");
    let ended = page.wait_notice(|n| n["kind"] == "ended" && n["request"] == json!(slow));
    assert_eq!(ended["end"], "cutShort");

    // Discovery and a schema fetch, by prefix and type.
    let query = page
        .bridge
        .discover(
            Some("robot"),
            Some("urn:pypi:spiri-robot:1.0:spirirobot.Battery"),
            page.now(),
        )
        .expect("the query goes out");
    let found = page.wait_notice(|n| n["kind"] == "discovered");
    assert_eq!(found["request"], query);
    assert_eq!(found["topic"], "robot/battery");
    assert_eq!(found["type"], "urn:pypi:spiri-robot:1.0:spirirobot.Battery");
    let fetch = page
        .bridge
        .fetch_schema("robot/battery", page.now())
        .expect("the fetch goes out");
    let schema = page.wait_notice(|n| n["kind"] == "schema" && n["request"] == json!(fetch));
    assert_eq!(
        schema["schema"]["x-remote-methods"]["set_limit"]["returns"]["type"],
        "integer"
    );
}

#[test]
fn a_raw_call_carries_its_own_payload_and_gets_raw_replies() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    let (node, address) = native();
    raw_owner(&node);
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    let mirror = page.mirror("robot/battery", r#"{"rawMethods": ["write"]}"#);

    // The caller's `beforeCall`: bytes of its own, its encoding and attachment, on a key the method's
    // template fills.
    let request = page
        .bridge
        .call_raw(
            mirror,
            "write",
            r#"{"path": "logs/today.txt"}"#,
            b"chunk",
            "application/zlib",
            Some(vec![7u8]),
            r#"{"timeout": 5000, "parameters": "a=1;b=2"}"#,
            page.now(),
        )
        .expect("the call goes out");
    let call = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
    });
    assert_eq!(call.method.as_str(), "write");
    assert_eq!(
        call.key_args,
        [("path".to_string(), "logs/today.txt".into())]
    );
    assert_eq!(call.parameters, "a=1;b=2");
    let sample = call.payload.clone().expect("the query carries its payload");
    assert_eq!(
        (sample.payload.bytes().as_ref(), sample.encoding.as_str()),
        (b"chunk".as_slice(), "application/zlib")
    );
    assert_eq!(
        sample.attachment.as_ref().map(|a| a.bytes().to_vec()),
        Some(vec![7u8])
    );

    // The owner's raw method answers with samples of its own; the page gets them as they are.
    node.with(|s| {
        s.reply_raw(
            call.query,
            Sample {
                payload: b"answer".to_vec().into(),
                encoding: "text/plain".into(),
                attachment: Some(vec![9u8].into()),
            },
        )?;
        s.finish(call.query)
    })
    .unwrap();
    let reply = page.wait_notice(|n| n["kind"] == "reply" && n["request"] == json!(request));
    assert_eq!(
        reply["ok"],
        json!({"raw": {"payload": "YW5zd2Vy", "encoding": "text/plain", "attachment": "CQ=="}})
    );
    let ended = page.wait_notice(|n| n["kind"] == "ended" && n["request"] == json!(request));
    assert_eq!(ended["end"], "done");

    // A caller that asks for raw replies of a method that answers the usual way reads the sample
    // back as a value: what `afterCall` does without one.
    let yaml = page
        .bridge
        .call(
            mirror,
            "set_limit",
            r#"{"value": {"percent": 80}}"#,
            r#"{"raw": true}"#,
            page.now(),
        )
        .expect("the call goes out");
    let call = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
    });
    node.with(|s| {
        s.reply(call.query, &v("80"))?;
        s.finish(call.query)
    })
    .unwrap();
    let reply = page.wait_notice(|n| n["kind"] == "reply" && n["request"] == json!(yaml));
    let raw = reply["ok"]["raw"].as_object().expect("a sample");
    assert_eq!(raw["encoding"], "application/yaml");
    let payload = STANDARD
        .decode(raw["payload"].as_str().unwrap())
        .expect("base64");
    assert_eq!(
        page.bridge
            .yaml_decode(&payload)
            .expect("the usual way reads"),
        r#"{"value":80}"#
    );
}

#[test]
fn the_page_answers_a_call_with_its_own_bytes() {
    let (node, address) = native();
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    let owner = page
        .bridge
        .create_owner(
            "browser/battery",
            1,
            r#"{"rawMethods": ["write"]}"#,
            page.now(),
        )
        .expect("an owner opens");
    let options = ObjectOptions {
        raw_methods: vec!["write".into()],
        ..ObjectOptions::default()
    };
    let mirror = node
        .with(|s| s.create_mirror("browser/battery", battery(), options))
        .unwrap();
    // Let both sides' key registrations reach zenoh before the query: a message sent to a
    // subscriber the router doesn't know yet is dropped.
    page.notices();

    let request = node
        .with(|s| {
            s.call_raw(
                mirror,
                "write",
                &[("path", "logs/today.txt")],
                Some(Sample {
                    payload: b"chunk".to_vec().into(),
                    encoding: "application/zlib".into(),
                    attachment: Some(vec![7u8].into()),
                }),
                CallOptions {
                    raw_replies: true,
                    ..CallOptions::default()
                },
            )
        })
        .unwrap();
    // The call arrives with its payload as it came: the page's raw method reads it itself.
    let call = page.wait_notice(|n| n["kind"] == "call");
    assert_eq!(call["object"], owner);
    assert_eq!(call["method"], "write");
    assert_eq!(call["keyArgs"], json!({"path": "logs/today.txt"}));
    assert_eq!(
        call["payload"],
        json!({"payload": "Y2h1bms=", "encoding": "application/zlib", "attachment": "Bw=="})
    );
    let query = call["query"].as_f64().expect("a query id");
    page.bridge
        .reply_raw(query, b"ok", "text/plain", None, page.now())
        .expect("the reply goes out");
    page.bridge
        .finish(query, page.now())
        .expect("the answer ends");
    let result = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Reply { request: r, result } if r == request => Some(result),
            _ => None,
        })
    });
    let Ok(Data::Raw(sample)) = result else { panic!("a raw reply, not a value") };
    assert_eq!(
        (sample.payload.bytes().as_ref(), sample.encoding.as_str()),
        (b"ok".as_slice(), "text/plain")
    );
    assert!(sample.attachment.is_none(), "none was given");
}

#[test]
fn a_native_call_is_answered_by_the_page() {
    let (node, address) = native();
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    let owner = page
        .bridge
        .create_owner(
            "browser/battery",
            1,
            r#"{"fields": {"voltage": {"priority": "interactive_high"}}}"#,
            page.now(),
        )
        .expect("an owner opens");
    page.bridge
        .set_field(owner, "voltage", r#"{"value": 12.5}"#, page.now())
        .unwrap();
    page.notices();
    let mirror = node
        .with(|s| s.create_mirror("browser/battery", battery(), ObjectOptions::default()))
        .unwrap();

    // The call arrives as JSON: the query, the key it came on, and the arguments.
    let request = node
        .with(|s| {
            s.call(
                mirror,
                "set_limit",
                vec![("percent".to_string(), v("80"))],
                Default::default(),
            )
        })
        .unwrap();
    let call = page.wait_notice(|n| n["kind"] == "call");
    assert_eq!(call["method"], "set_limit");
    assert_eq!(call["object"], owner);
    assert_eq!(call["keyArgs"], json!({}));
    assert_eq!(call["args"], json!({"value": {"percent": 80}}));
    let query = call["query"].as_f64().expect("a query id");
    page.bridge
        .reply(query, r#"{"value": 80}"#, page.now())
        .expect("the reply goes out");
    page.bridge
        .finish(query, page.now())
        .expect("the answer ends");
    let result = pumping(&mut page, || {
        native_wait(&node, |n| match n {
            Notice::Reply { request: r, result } if r == request => Some(result),
            _ => None,
        })
    });
    assert_eq!(result, Ok(Data::Value(v("80"))));

    // The second call gets an error; the third is a fetch of this object's schema.
    node.with(|s| s.call(mirror, "set_limit", vec![], Default::default()))
        .unwrap();
    let call = page.wait_notice(|n| n["kind"] == "call");
    page.bridge
        .reply_error(
            call["query"].as_f64().unwrap(),
            "ValueError",
            "too high",
            page.now(),
        )
        .expect("the error goes out");

    // A mirror watching this owner hears about its own subscriptions, and the page sees whether
    // anyone listens to its fields.
    node.with(|s| s.subscribe(mirror, "@video")).unwrap();
    page.notices();
    assert!(
        page.bridge
            .has_listeners(owner, Some("@video"))
            .expect("the owner answers")
    );
    assert!(
        page.bridge
            .has_listeners(owner, None)
            .expect("the owner answers")
    );
    let fetch = node.with(|s| s.fetch_schema("browser/battery")).unwrap();
    let _ = fetch;
    page.notices();
}

#[test]
fn a_mirror_subscribes_and_rehydrates() {
    let (node, address) = native();
    native_owner(&node);
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    let mirror = page.mirror("robot/battery", "{}");
    // A field on demand is held; holding it again keeps one subscription, and dropping it twice
    // takes that one away.
    assert!(
        page.bridge
            .subscribe(mirror, "@video", page.now())
            .expect("the field is held")
    );
    assert!(
        !page.bridge.subscribe(mirror, "@video", page.now()).unwrap(),
        "held again"
    );
    assert!(
        !page
            .bridge
            .unsubscribe(mirror, "@video", page.now())
            .unwrap(),
        "still held"
    );
    assert!(
        page.bridge
            .unsubscribe(mirror, "@video", page.now())
            .expect("dropped")
    );
    // A field a mirror always follows isn't there to subscribe to.
    let why = page
        .bridge
        .subscribe(mirror, "voltage", page.now())
        .unwrap_err();
    assert!(why.contains("on demand"), "{why}");
    page.bridge
        .rehydrate(mirror, page.now())
        .expect("a mirror rehydrates");
    let notice = page.wait_notice(|n| n["kind"] == "rehydrated" && n["complete"] == true);
    assert_eq!(notice["object"], 1);
}

#[test]
fn the_link_closes_and_says_so() {
    let (_node, address) = native();
    let mut page = Page::connect(&address);
    page.bridge.add_type(SCHEMA).unwrap();
    page.bridge
        .create_mirror("robot/battery", 1, "{}", page.now())
        .unwrap();
    assert!(page.bridge.connected());
    assert!(page.bridge.next_deadline() > 0.0, "the lease is timed");
    page.bridge.close(page.now());
    let deadline = Instant::now() + Duration::from_secs(2);
    while page.bridge.closed().is_none() {
        assert!(Instant::now() < deadline, "the close went out");
        page.pump();
    }
    assert!(!page.bridge.connected());
    let why = page.bridge.closed().expect("the link says why it stopped");
    assert!(!why.is_empty(), "{why}");
}

/// Pump the page on its own thread while `f` waits on the native side.
fn pumping<R>(page: &mut Page, f: impl FnOnce() -> R + Send) -> R
where
    R: Send,
{
    std::thread::scope(|scope| {
        let result = scope.spawn(f);
        while !result.is_finished() {
            page.pump();
        }
        result.join().unwrap()
    })
}

/// `common::ROBOT` as JSON: the same type, registered by a page.
const ROBOT_SCHEMA: &str = r##"{
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "x-spirisynq-schema": 3,
    "$id": "urn:pypi:spiri-robot:1.0:spirirobot.Robot",
    "properties": {
        "name": {"type": "string"},
        "gps": {"$ref": "#/$defs/Gps"}
    },
    "$defs": {
        "Gps": {
            "title": "Gps",
            "type": "object",
            "x-sync": "fields",
            "properties": {"latitude": {"type": "number"}, "longitude": {"type": "number"}}
        }
    }
}"##;

/// A struct field another process writes a part of: the page applies the part, and the exchange
/// stops there. Every key is a key of its own, so a sub-field put arrives as its own notice.
#[test]
fn a_page_applies_a_write_to_a_sub_field() {
    let (node, address) = native();
    let owner = node
        .with(|s| {
            let owner = s.create_owner("robot/drone", robot(), ObjectOptions::default())?;
            s.set_field(owner, "gps", v("{latitude: 45.0, longitude: -73.0}"))?;
            Ok::<_, spirisynq_core::Error>(owner)
        })
        .unwrap();
    let mut page = Page::connect(&address);
    assert_eq!(page.bridge.add_type(ROBOT_SCHEMA), Ok(1));
    let mirror = page.mirror("robot/drone", "{}");

    let notice = page.wait_notice(|n| n["kind"] == "incoming" && n["path"] == "gps");
    assert_eq!(
        notice["value"],
        json!({"latitude": 45.0, "longitude": -73.0})
    );
    page.bridge
        .set_field_local(
            mirror,
            "gps",
            &json!({ "value": notice["value"] }).to_string(),
            page.now(),
        )
        .expect("the whole field is kept");

    // One sub-field changes: the owner puts that part alone, on its own key.
    node.with(|s| s.set_field(owner, "gps/latitude", v("46.5")))
        .unwrap();
    let notice = page.wait_notice(|n| n["kind"] == "incoming" && n["path"] == "gps/latitude");
    assert_eq!(notice["value"], 46.5);
    page.bridge
        .set_field_local(
            mirror,
            "gps/latitude",
            &json!({ "value": notice["value"] }).to_string(),
            page.now(),
        )
        .expect("the part is kept");

    // Keeping a value that arrived puts nothing back: the page hears no second write of it.
    let held: Json = serde_json::from_str(&page.bridge.field(mirror, "gps").unwrap()).unwrap();
    assert_eq!(
        held,
        json!({"value": {"latitude": 46.5, "longitude": -73.0}})
    );
    let again = page
        .notices()
        .into_iter()
        .filter(|n| {
            n["kind"] == "incoming" && n["path"].as_str().is_some_and(|p| p.starts_with("gps"))
        })
        .collect::<Vec<_>>();
    assert!(again.is_empty(), "the write came back: {again:?}");
}
