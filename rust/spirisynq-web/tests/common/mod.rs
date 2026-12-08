#![allow(dead_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use spirisynq_zenoh::zenoh::{self, Config, Wait};

/// A zenoh 1.10 peer for the link to connect to: loopback TCP, no multicast scouting.
pub fn peer() -> (zenoh::Session, String) {
    let mut config = Config::default();
    config
        .insert_json5("listen/endpoints", r#"["tcp/127.0.0.1:0"]"#)
        .unwrap();
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .unwrap();
    let session = zenoh::open(config).wait().expect("a zenoh peer opens");
    let locator = session.info().locators().wait()[0].to_string();
    let address = locator.trim_start_matches("tcp/").to_string();
    (session, address)
}

/// A TCP connection carrying batches, each prefixed with its length, as zenoh's TCP link does.
pub struct Wire {
    stream: TcpStream,
    buffer: Vec<u8>,
    start: Instant,
}

impl Wire {
    pub fn connect(address: &str) -> Wire {
        let stream = TcpStream::connect(address).expect("the peer listens");
        stream.set_nodelay(true).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        Wire {
            stream,
            buffer: Vec::new(),
            start: Instant::now(),
        }
    }

    /// The time since the wire connected, the clock the link runs on.
    pub fn now(&self) -> Duration {
        self.start.elapsed()
    }

    pub fn send(&mut self, batch: &[u8]) {
        let mut framed = (batch.len() as u16).to_le_bytes().to_vec();
        framed.extend_from_slice(batch);
        self.stream.write_all(&framed).expect("the peer reads");
    }

    /// The batches that arrived, waiting a few milliseconds for the first.
    pub fn receive(&mut self) -> Vec<Vec<u8>> {
        let mut chunk = [0u8; 65536];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                Err(e) => panic!("{e}"),
            }
        }
        let mut batches = Vec::new();
        while self.buffer.len() >= 2 {
            let len = u16::from_le_bytes([self.buffer[0], self.buffer[1]]) as usize;
            if self.buffer.len() < 2 + len {
                break;
            }
            batches.push(self.buffer[2..2 + len].to_vec());
            self.buffer.drain(..2 + len);
        }
        batches
    }
}

/// Poll `f` until it's true, for up to five seconds.
pub fn wait_for(mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[allow(unused_imports)]
pub use spirisynq_core::{Data, Notice, ObjectOptions, Origin};
use spirisynq_schema::TypeSchema;
use spirisynq_web::runtime::Runtime;
use spirisynq_yaml::Value;
use spirisynq_zenoh::Node;
use std::sync::Arc;

pub const BATTERY: &str = r##"
$schema: https://json-schema.org/draft/2020-12/schema
x-spirisynq-schema: 3
$id: urn:pypi:spiri-robot:1.0:spirirobot.Battery
properties:
  voltage: {type: number}
  image: {type: string, x-yaml-tag: "!!binary", x-skip-rehydrate: true}
  "@video": {type: string, x-yaml-tag: "!!binary"}
x-remote-methods:
  set_limit:
    parameters: {type: object, properties: {percent: {type: integer}}}
    returns: {type: integer}
  write:
    x-key: write/data/{path}
    parameters: {type: object, properties: {path: {type: string}, offset: {type: integer}}}
    returns: {}
"##;

pub fn battery() -> Arc<TypeSchema> {
    let value = spirisynq_yaml::parse(BATTERY).expect("test YAML parses");
    Arc::new(TypeSchema::from_value(value).unwrap_or_else(|e| panic!("{e}")))
}

/// A type with a struct field: its sub-fields travel on keys of their own (`gps/latitude`).
pub const ROBOT: &str = r##"
$schema: https://json-schema.org/draft/2020-12/schema
x-spirisynq-schema: 3
$id: urn:pypi:spiri-robot:1.0:spirirobot.Robot
properties:
  name: {type: string}
  gps: {$ref: "#/$defs/Gps"}
$defs:
  Gps:
    title: Gps
    type: object
    x-sync: fields
    properties:
      latitude: {type: number}
      longitude: {type: number}
"##;

pub fn robot() -> Arc<TypeSchema> {
    let value = spirisynq_yaml::parse(ROBOT).expect("test YAML parses");
    Arc::new(TypeSchema::from_value(value).unwrap_or_else(|e| panic!("{e}")))
}

pub fn v(text: &str) -> Value {
    spirisynq_yaml::parse(text).expect("test YAML parses")
}

/// A native node, listening on loopback TCP for the web runtime to connect to.
pub fn native() -> (Node, String) {
    let mut config = Config::default();
    config
        .insert_json5("listen/endpoints", r#"["tcp/127.0.0.1:0"]"#)
        .unwrap();
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .unwrap();
    let node = Node::open(config).expect("a node opens");
    let locator = node.zenoh().info().locators().wait()[0].to_string();
    (node, locator.trim_start_matches("tcp/").to_string())
}

/// The web runtime over a TCP wire, pumped by hand.
pub struct Web {
    pub runtime: Runtime,
    pub wire: Wire,
}

impl Web {
    /// Connect to `address` and finish the handshake.
    pub fn connect(address: &str) -> Web {
        let wire = Wire::connect(address);
        let mut zid = [0u8; 16];
        zid[..8].copy_from_slice(
            &(std::process::id() as u64 ^ wire.now().as_nanos() as u64 ^ 0x5eed).to_le_bytes(),
        );
        zid[8] = 1;
        let runtime = Runtime::new(zid, 7, wire.now());
        let mut web = Web { runtime, wire };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !web.runtime.is_connected() {
            assert!(
                Instant::now() < deadline,
                "no handshake: {:?}",
                web.runtime.closed()
            );
            web.pump();
        }
        web
    }

    /// Carry batches both ways once, and tick.
    pub fn pump(&mut self) {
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

    pub fn with<R>(&mut self, f: impl FnOnce(&mut spirisynq_core::Session) -> R) -> R {
        let now = self.wire.now();
        let result = self.runtime.with(now, f);
        self.pump();
        result
    }

    /// Pump until `pick` takes a notice, for up to five seconds.
    pub fn wait_for<T>(&mut self, mut pick: impl FnMut(Notice) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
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

    /// Pump for a moment, returning the notices that came.
    pub fn settle(&mut self) -> Vec<Notice> {
        let until = Instant::now() + Duration::from_millis(300);
        let mut notices = Vec::new();
        while Instant::now() < until {
            self.pump();
            while let Some(n) = self.runtime.poll_notice() {
                notices.push(n);
            }
        }
        notices
    }
}

/// The node's next notice that `pick` takes, for up to five seconds.
pub fn native_wait<T>(node: &Node, mut pick: impl FnMut(Notice) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let notice = node.notices().recv_timeout(left).expect("a notice in time");
        if let Some(found) = pick(notice) {
            return found;
        }
    }
}
