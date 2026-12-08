//! A web session behind a peer that serves it, as `synq zenoh serve` does. The page arrives over a
//! WebSocket, the owner is a second native node over TCP, and multicast scouting is off, so nothing
//! finds anything on its own. This is the shape that failed before `spirisynq-web/src/client.rs`: the
//! mirror got no liveliness token and no rehydrate reply, while the same setup over TCP passed. It
//! lives here because only the TypeScript package used to cover it. See ticket #f7efae3.

mod common;

use common::*;

use spirisynq_web::runtime::Runtime;
use spirisynq_zenoh::Node;
use spirisynq_zenoh::zenoh::Config;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// A WebSocket carrying batches, one binary message per batch, as zenoh's ws link does.
struct WsWire {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    start: Instant,
}

impl WsWire {
    /// Open a client WebSocket to the gateway's ws port, with the read timeout the pump runs on.
    /// The acceptor takes a moment to come up, so connecting is retried for ten seconds.
    fn connect(port: u16) -> WsWire {
        let url = format!("ws://127.0.0.1:{port}");
        let deadline = Instant::now() + Duration::from_secs(10);
        let (socket, _) = loop {
            match tungstenite::connect(&url) {
                Ok(upgraded) => break upgraded,
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused) =>
                {
                    assert!(Instant::now() < deadline, "the ws port never listened");
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("{url}: {e}"),
            }
        };
        // A cloned handle shares the socket, so these options reach the connection tungstenite reads.
        let MaybeTlsStream::Plain(plain) = socket.get_ref() else {
            panic!("a plain ws connection to loopback");
        };
        let raw = plain.try_clone().expect("a handle to it");
        raw.set_nodelay(true).unwrap();
        raw.set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        WsWire {
            socket,
            start: Instant::now(),
        }
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn send(&mut self, batch: &[u8]) {
        self.socket
            .send(Message::Binary(batch.to_vec()))
            .expect("the gateway reads");
    }

    /// The messages that arrived, waiting a few milliseconds for the first.
    fn receive(&mut self) -> Vec<Vec<u8>> {
        let mut batches = Vec::new();
        loop {
            match self.socket.read() {
                Ok(Message::Binary(bytes)) => batches.push(bytes),
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(e) => panic!("{e}"),
            }
        }
        batches
    }
}

/// The web runtime over a WebSocket, pumped by hand: `common::Web` with a ws wire.
struct Page {
    runtime: Runtime,
    wire: WsWire,
}

impl Page {
    /// Connect to the gateway's ws port and finish the zenoh link handshake.
    fn connect(port: u16) -> Page {
        let wire = WsWire::connect(port);
        let mut zid = [0u8; 16];
        zid[..8].copy_from_slice(
            &(std::process::id() as u64 ^ wire.now().as_nanos() as u64 ^ 0xfeed).to_le_bytes(),
        );
        zid[8] = 2;
        let runtime = Runtime::new(zid, 7, wire.now());
        let mut page = Page { runtime, wire };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !page.runtime.is_connected() {
            assert!(
                Instant::now() < deadline,
                "no handshake over ws: {:?}",
                page.runtime.closed()
            );
            page.pump();
        }
        page
    }

    fn pump(&mut self) {
        while let Some(batch) = self.runtime.poll_output() {
            self.wire.send(&batch);
        }
        for batch in self.wire.receive() {
            let now = self.wire.now();
            self.runtime.receive(&batch, now);
        }
        let now = self.wire.now();
        self.runtime.tick(now);
        while let Some(batch) = self.runtime.poll_output() {
            self.wire.send(&batch);
        }
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut spirisynq_core::Session) -> R) -> R {
        let now = self.wire.now();
        let result = self.runtime.with(now, f);
        self.pump();
        result
    }

    /// Every notice that came in a moment of pumping. `wait_for` drops the notices its pattern
    /// doesn't take, so a test that wants several reads them here instead.
    fn notes(&mut self) -> Vec<Notice> {
        self.pump();
        let mut notices = Vec::new();
        while let Some(notice) = self.runtime.poll_notice() {
            notices.push(notice);
        }
        notices
    }

    /// Pump until `pick` takes a notice, for up to ten seconds: two links and a join take longer
    /// than the one link the TCP tests run on.
    fn wait_for<T>(&mut self, mut pick: impl FnMut(Notice) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            while let Some(notice) = self.runtime.poll_notice() {
                if let Some(found) = pick(notice) {
                    return found;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for a notice");
            self.pump();
        }
    }
}

/// A port the OS has handed out and we've let go again, so zenoh can listen there by number. An
/// ephemeral `ws/127.0.0.1:0` listener reports no locator (`info().locators()` stays empty for it,
/// unlike TCP), and the page needs the number to dial.
fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
    listener.local_addr().expect("its address").port()
}

/// A node that serves a page, in the shape `synq zenoh serve` runs: it listens on a WebSocket and on
/// TCP, and finds nothing by multicast. Returns it with the ws port and the TCP address to join.
fn gateway() -> (Node, u16, String) {
    let ws_port = free_port();
    let tcp_port = free_port();
    let mut config = Config::default();
    config
        .insert_json5(
            "listen/endpoints",
            &format!(r#"["ws/127.0.0.1:{ws_port}", "tcp/127.0.0.1:{tcp_port}"]"#),
        )
        .unwrap();
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .unwrap();
    let node = Node::open(config).expect("a node opens");
    (node, ws_port, format!("127.0.0.1:{tcp_port}"))
}

/// Declare an owner on a native node and give it a value.
fn native_owner(node: &Node, topic: &str) -> spirisynq_core::ObjectId {
    node.with(|s| {
        let owner = s.create_owner(topic, battery(), ObjectOptions::default())?;
        s.set_field(owner, "voltage", v("12.5"))?;
        Ok::<_, spirisynq_core::Error>(owner)
    })
    .unwrap()
}

/// A node that joins the gateway over TCP, as another process would: no multicast.
fn joiner(tcp: &str) -> Node {
    let mut config = Config::default();
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .unwrap();
    config
        .insert_json5("connect/endpoints", &format!(r#"["tcp/{tcp}"]"#))
        .unwrap();
    Node::open(config).expect("a node joins the gateway")
}

#[test]
fn a_web_mirror_of_an_owner_behind_a_serving_peer() {
    let (_gateway, ws_port, tcp_address) = gateway();
    let owner_node = joiner(&tcp_address);
    let mut page = Page::connect(ws_port);

    // The owner is declared after the page is connected, so the page learns of it across both links.
    let owner = native_owner(&owner_node, "robot/battery");
    let mirror = page
        .with(|s| s.create_mirror("robot/battery", battery(), ObjectOptions::default()))
        .expect("a mirror");
    // The value, a whole rehydrate and the owner's liveliness token all have to cross the serving
    // peer. Read them together: they arrive in any order, and one wait takes only what it matches.
    let mut arrived = None;
    let mut complete = None;
    let mut alive = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while arrived.is_none() || complete.is_none() || alive.is_none() {
        for notice in page.notes() {
            match notice {
                Notice::Incoming {
                    path, data, origin, ..
                } if path == "voltage" => arrived = Some((data, origin)),
                Notice::Rehydrated { complete: c, .. } => complete = Some(c),
                Notice::Alive { object, alive: a } if object == mirror => alive = Some(a),
                _ => {}
            }
        }
        assert!(
            Instant::now() < deadline,
            "value: {arrived:?}, rehydrate: {complete:?}, alive: {alive:?}"
        );
    }
    assert_eq!(
        arrived,
        Some((Data::Value(v("12.5")), Origin::Rehydrate)),
        "the owner's value arrives through the serving peer"
    );
    // A liveliness token is what makes the fetch complete: without one the answer would be cut short.
    assert_eq!(complete, Some(true), "the rehydrate ended whole");
    assert_eq!(alive, Some(true), "the owner's liveliness token crossed");

    owner_node
        .with(|s| s.set_field(owner, "voltage", v("13.0")))
        .unwrap();
    let origin = page.wait_for(|notice| match notice {
        Notice::Incoming { path, origin, .. } if path == "voltage" => Some(origin),
        _ => None,
    });
    assert_eq!(origin, Origin::Owner);

    page.with(|s| s.set_field(mirror, "voltage", v("11.0")))
        .unwrap();
    let origin = native_wait(&owner_node, |notice| match notice {
        Notice::Incoming { path, origin, .. } if path == "voltage" => Some(origin),
        _ => None,
    });
    assert_eq!(origin, Origin::Write);
}

#[test]
fn a_web_mirror_of_an_owner_declared_before_it_joins() {
    let (_gateway, ws_port, tcp_address) = gateway();
    let owner_node = joiner(&tcp_address);
    native_owner(&owner_node, "robot/battery");
    // The two native peers link first, so the page joins a network that already has the owner.
    std::thread::sleep(Duration::from_millis(200));
    let mut page = Page::connect(ws_port);
    let mirror = page
        .with(|s| s.create_mirror("robot/battery", battery(), ObjectOptions::default()))
        .expect("a mirror");
    let value = page.wait_for(|notice| match notice {
        Notice::Incoming {
            path, data, origin, ..
        } if path == "voltage" => Some((data, origin)),
        _ => None,
    });
    assert_eq!(value, (Data::Value(v("12.5")), Origin::Rehydrate));

    page.with(|s| s.set_field(mirror, "voltage", v("9.0")))
        .unwrap();
    let data = native_wait(&owner_node, |notice| match notice {
        Notice::Incoming { path, data, .. } if path == "voltage" => Some(data),
        _ => None,
    });
    assert_eq!(data, Data::Value(v("9.0")));
}
