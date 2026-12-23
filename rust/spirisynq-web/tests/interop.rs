//! The web runtime with a native SpiriSynq node, over a real zenoh link.

mod common;

use common::*;

#[test]
fn a_web_mirror_of_a_native_owner() {
    let (node, address) = native();
    let owner = node
        .with(|s| {
            let owner = s.create_owner("robot/battery", battery(), ObjectOptions::default())?;
            s.set_field(owner, "voltage", v("12.5"))?;
            Ok::<_, spirisynq_core::Error>(owner)
        })
        .unwrap();
    let mut web = Web::connect(&address);
    let mirror = web
        .with(|s| s.create_mirror("robot/battery", battery(), ObjectOptions::default()))
        .unwrap();
    let (data, origin) = web.wait_for(|n| match n {
        Notice::Incoming {
            path, data, origin, ..
        } if path == "voltage" => Some((data, origin)),
        _ => None,
    });
    assert_eq!((data, origin), (Data::Value(v("12.5")), Origin::Rehydrate));
    let complete = web.wait_for(|n| match n {
        Notice::Rehydrated { complete, .. } => Some(complete),
        _ => None,
    });
    assert!(complete);
    // The owner's values arrive as the owner's.
    node.with(|s| s.set_field(owner, "voltage", v("13.0")))
        .unwrap();
    let (data, origin) = web.wait_for(|n| match n {
        Notice::Incoming {
            path, data, origin, ..
        } if path == "voltage" => Some((data, origin)),
        _ => None,
    });
    assert_eq!((data, origin), (Data::Value(v("13.0")), Origin::Owner));
    // A write from the web reaches the owner.
    web.with(|s| s.set_field(mirror, "voltage", v("11.0")))
        .unwrap();
    let origin = native_wait(&node, |n| match n {
        Notice::Incoming { path, origin, .. } if path == "voltage" => Some(origin),
        _ => None,
    });
    assert_eq!(origin, Origin::Write);
}

use spirisynq_core::{CallOptions, FieldOptions, ObjectId, ReplyError, RequestEnd, Sample};

fn native_owner(node: &spirisynq_zenoh::Node, topic: &str) -> ObjectId {
    node.with(|s| {
        let owner = s.create_owner(topic, battery(), ObjectOptions::default())?;
        s.set_field(owner, "voltage", v("12.5"))?;
        Ok::<_, spirisynq_core::Error>(owner)
    })
    .unwrap()
}

fn web_mirror(web: &mut Web, topic: &str, options: ObjectOptions) -> ObjectId {
    let mirror = web
        .with(|s| s.create_mirror(topic, battery(), options))
        .unwrap();
    let complete = web.wait_for(|n| match n {
        Notice::Rehydrated { complete, .. } => Some(complete),
        _ => None,
    });
    assert!(complete);
    mirror
}

/// Pump the web runtime on a thread of its own while `f` runs, for code that waits on the
/// native side.
fn pumping<R>(web: &mut Web, f: impl FnOnce() -> R + Send) -> R
where
    R: Send,
{
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let result = scope.spawn(|| {
            let r = f();
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            r
        });
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            web.pump();
        }
        result.join().unwrap()
    })
}

#[test]
fn a_native_mirror_of_a_web_owner() {
    let (node, address) = native();
    let mut web = Web::connect(&address);
    let owner = web
        .with(|s| {
            let owner = s.create_owner("browser/battery", battery(), ObjectOptions::default())?;
            s.set_field(owner, "voltage", v("12.5"))?;
            Ok::<_, spirisynq_core::Error>(owner)
        })
        .unwrap();
    web.settle();
    let mirror = node
        .with(|s| s.create_mirror("browser/battery", battery(), ObjectOptions::default()))
        .unwrap();
    let (data, origin) = pumping(&mut web, || {
        native_wait(&node, |n| match n {
            Notice::Incoming {
                path, data, origin, ..
            } if path == "voltage" => Some((data, origin)),
            _ => None,
        })
    });
    assert_eq!((data, origin), (Data::Value(v("12.5")), Origin::Rehydrate));
    let complete = pumping(&mut web, || {
        native_wait(&node, |n| match n {
            Notice::Rehydrated { complete, .. } => Some(complete),
            _ => None,
        })
    });
    assert!(complete);
    web.with(|s| s.set_field(owner, "voltage", v("13.0")))
        .unwrap();
    let (data, origin) = pumping(&mut web, || {
        native_wait(&node, |n| match n {
            Notice::Incoming {
                path, data, origin, ..
            } if path == "voltage" => Some((data, origin)),
            _ => None,
        })
    });
    assert_eq!((data, origin), (Data::Value(v("13.0")), Origin::Owner));
    node.with(|s| s.set_field(mirror, "voltage", v("11.0")))
        .unwrap();
    let origin = web.wait_for(|n| match n {
        Notice::Incoming { path, origin, .. } if path == "voltage" => Some(origin),
        _ => None,
    });
    assert_eq!(origin, Origin::Write);
}

#[test]
fn a_web_call_to_a_native_owner() {
    let (node, address) = native();
    native_owner(&node, "robot/battery");
    let mut web = Web::connect(&address);
    let mirror = web_mirror(&mut web, "robot/battery", ObjectOptions::default());
    let args = vec![("percent".to_string(), v("80"))];
    let request = web
        .with(|s| s.call(mirror, "set_limit", args, CallOptions::default()))
        .unwrap();
    let call = pumping(&mut web, || {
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
    let result = web.wait_for(|n| match n {
        Notice::Reply { request: r, result } if r == request => Some(result),
        _ => None,
    });
    assert_eq!(result, Ok(Data::Value(v("80"))));
    let end = web.wait_for(|n| match n {
        Notice::RequestEnded { request: r, end } if r == request => Some(end),
        _ => None,
    });
    assert_eq!(end, RequestEnd::Done);
}

#[test]
fn a_native_call_to_a_web_owner_that_fails() {
    let (node, address) = native();
    let mut web = Web::connect(&address);
    web.with(|s| s.create_owner("browser/battery", battery(), ObjectOptions::default()))
        .unwrap();
    web.settle();
    let mirror = node
        .with(|s| s.create_mirror("browser/battery", battery(), ObjectOptions::default()))
        .unwrap();
    let args = vec![("percent".to_string(), v("80"))];
    let request = node
        .with(|s| s.call(mirror, "set_limit", args, CallOptions::default()))
        .unwrap();
    let call = web.wait_for(|n| match n {
        Notice::Call(call) => Some(call),
        _ => None,
    });
    web.with(|s| s.reply_error(call.query, "ValueError", "too high"))
        .unwrap();
    let result = pumping(&mut web, || {
        native_wait(&node, |n| match n {
            Notice::Reply { request: r, result } if r == request => Some(result),
            _ => None,
        })
    });
    let remote = ReplyError::Remote {
        kind: "ValueError".into(),
        message: "too high".into(),
    };
    assert_eq!(result, Err(remote));
    let end = pumping(&mut web, || {
        native_wait(&node, |n| match n {
            Notice::RequestEnded { request: r, end } if r == request => Some(end),
            _ => None,
        })
    });
    assert_eq!(end, RequestEnd::Failed);
}

#[test]
fn a_mirror_and_its_owner_in_one_web_runtime() {
    let (_node, address) = native();
    let mut web = Web::connect(&address);
    let owner = web
        .with(|s| {
            let owner = s.create_owner("browser/battery", battery(), ObjectOptions::default())?;
            s.set_field(owner, "voltage", v("12.5"))?;
            Ok::<_, spirisynq_core::Error>(owner)
        })
        .unwrap();
    let mirror = web_mirror(&mut web, "browser/battery", ObjectOptions::default());
    web.with(|s| s.set_field(owner, "voltage", v("14.0")))
        .unwrap();
    let (data, origin) = web.wait_for(|n| match n {
        Notice::Incoming {
            object,
            path,
            data,
            origin,
        } if object == mirror && path == "voltage" => Some((data, origin)),
        _ => None,
    });
    assert_eq!((data, origin), (Data::Value(v("14.0")), Origin::Owner));
    let request = web
        .with(|s| s.call(mirror, "set_limit", vec![], CallOptions::default()))
        .unwrap();
    let call = web.wait_for(|n| match n {
        Notice::Call(call) => Some(call),
        _ => None,
    });
    web.with(|s| {
        s.reply(call.query, &v("1"))?;
        s.finish(call.query)
    })
    .unwrap();
    let end = web.wait_for(|n| match n {
        Notice::RequestEnded { request: r, end } if r == request => Some(end),
        _ => None,
    });
    assert_eq!(end, RequestEnd::Done);
}

fn image_options() -> ObjectOptions {
    let raw = FieldOptions {
        raw: true,
        ..Default::default()
    };
    ObjectOptions {
        fields: vec![("image".into(), raw)],
        ..Default::default()
    }
}

#[test]
fn large_values_cross_in_fragments() {
    let (node, address) = native();
    let owner = native_owner(&node, "robot/battery");
    let mut web = Web::connect(&address);
    web_mirror(&mut web, "robot/battery", image_options());
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let sample = Sample::new(big.clone(), "image/png");
    node.with(|s| s.send_raw(owner, "image", sample)).unwrap();
    let data = web.wait_for(|n| match n {
        Notice::Incoming { path, data, .. } if path == "image" => Some(data),
        _ => None,
    });
    assert_eq!(data, Data::Raw(Sample::new(big.clone(), "image/png")));

    let web_owner = web
        .with(|s| s.create_owner("browser/battery", battery(), image_options()))
        .unwrap();
    web.settle();
    node.with(|s| s.create_mirror("browser/battery", battery(), image_options()))
        .unwrap();
    pumping(&mut web, || {
        native_wait(&node, |n| {
            matches!(n, Notice::Rehydrated { .. }).then_some(())
        })
    });
    let sample = Sample::new(big.clone(), "my/encoding;v1");
    web.with(|s| s.send_raw(web_owner, "image", sample))
        .unwrap();
    let data = pumping(&mut web, || {
        native_wait(&node, |n| match n {
            Notice::Incoming { path, data, .. } if path == "image" => Some(data),
            _ => None,
        })
    });
    assert_eq!(data, Data::Raw(Sample::new(big, "my/encoding;v1")));
}

#[test]
fn the_owner_leaving_is_seen() {
    let (node, address) = native();
    let owner = native_owner(&node, "robot/battery");
    let mut web = Web::connect(&address);
    let mirror = web_mirror(&mut web, "robot/battery", ObjectOptions::default());
    node.with(|s| s.close(owner)).unwrap();
    let alive = web.wait_for(|n| match n {
        Notice::Alive { object, alive } if object == mirror => Some(alive),
        _ => None,
    });
    assert!(!alive);
}

#[test]
fn listeners_are_seen_through_the_router() {
    let (node, address) = native();
    let mut web = Web::connect(&address);
    let quiet = FieldOptions {
        ignore_incoming: true,
        ..Default::default()
    };
    let options = ObjectOptions {
        fields: vec![("voltage".into(), quiet)],
        ..Default::default()
    };
    web.with(|s| s.create_owner("browser/battery", battery(), options))
        .unwrap();
    web.settle();
    let mirror = node
        .with(|s| s.create_mirror("browser/battery", battery(), ObjectOptions::default()))
        .unwrap();
    let listening = web.wait_for(|n| match n {
        Notice::Listeners {
            path, listening, ..
        } if path == "voltage" => Some(listening),
        _ => None,
    });
    assert!(listening);
    node.with(|s| s.close(mirror)).unwrap();
    let listening = web.wait_for(|n| match n {
        Notice::Listeners {
            path, listening, ..
        } if path == "voltage" => Some(listening),
        _ => None,
    });
    assert!(!listening);
}

#[test]
fn a_call_nobody_answers_in_time_is_cut_short() {
    let (node, address) = native();
    native_owner(&node, "robot/battery");
    let mut web = Web::connect(&address);
    let mirror = web_mirror(&mut web, "robot/battery", ObjectOptions::default());
    let options = CallOptions {
        timeout_ms: Some(200),
        ..Default::default()
    };
    let request = web
        .with(|s| s.call(mirror, "set_limit", vec![], options))
        .unwrap();
    // The owner takes the call and never answers it.
    let end = web.wait_for(|n| match n {
        Notice::RequestEnded { request: r, end } if r == request => Some(end),
        _ => None,
    });
    assert_eq!(end, RequestEnd::CutShort);
}

#[test]
fn discovery_finds_native_objects() {
    let (node, address) = native();
    native_owner(&node, "robot/battery");
    let mut web = Web::connect(&address);
    let request = web.with(|s| s.discover(None, None)).unwrap();
    let metadata = web.wait_for(|n| match n {
        Notice::Discovered {
            request: r,
            metadata,
        } if r == request => Some(metadata),
        _ => None,
    });
    assert_eq!(metadata.topic, "robot/battery");
    assert_eq!(metadata.owner, node.zid());
}

#[test]
fn a_web_mirror_of_an_owner_behind_its_peer() {
    // The owner is on one node; the web runtime connects to another, as to `synq zenoh serve`.
    let (gateway, address) = native();
    let locator = format!("tcp/{address}");
    let mut config = spirisynq_zenoh::zenoh::Config::default();
    config
        .insert_json5("connect/endpoints", &format!(r#"["{locator}"]"#))
        .unwrap();
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .unwrap();
    let node = spirisynq_zenoh::Node::open(config).unwrap();
    common::wait_for(|| {
        use spirisynq_zenoh::zenoh::Wait;
        gateway.zenoh().info().peers_zid().wait().count() == 1
    });
    native_owner(&node, "robot/battery");
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut web = Web::connect(&address);
    let mirror = web_mirror(&mut web, "robot/battery", ObjectOptions::default());
    let alive = web.runtime.core().alive(mirror).unwrap();
    assert!(alive);
}

#[test]
fn a_web_mirror_of_an_owner_that_joins_after_it() {
    let (gateway, address) = native();
    let mut web = Web::connect(&address);
    let locator = format!("tcp/{address}");
    let mut config = spirisynq_zenoh::zenoh::Config::default();
    config
        .insert_json5("connect/endpoints", &format!(r#"["{locator}"]"#))
        .unwrap();
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .unwrap();
    let node = spirisynq_zenoh::Node::open(config).unwrap();
    common::wait_for(|| {
        use spirisynq_zenoh::zenoh::Wait;
        gateway.zenoh().info().peers_zid().wait().count() == 1
    });
    native_owner(&node, "robot/battery");
    std::thread::sleep(std::time::Duration::from_millis(300));
    web.settle();
    let mirror = web_mirror(&mut web, "robot/battery", ObjectOptions::default());
    assert!(web.runtime.core().alive(mirror).unwrap());
}
