//! The core over a client session: what the browser binding drives, sans I/O.
//!
//! The caller carries batches between [`Runtime::poll_output`] and [`Runtime::receive`], calls
//! [`Runtime::tick`] by [`Runtime::next_deadline`], and works the core through
//! [`Runtime::with`]. Everything runs on the caller's thread, the page's event loop in the
//! browser: there are no threads and no clock of its own.

use std::time::Duration;

use spirisynq_core::{Notice, Session};
use zenoh_proto::fields::ZenohIdProto;

use crate::client::Client;

/// The engine over a zenoh client session.
pub struct Runtime {
    core: Session,
    client: Client,
}

impl Runtime {
    /// A runtime whose session id is `zid` (16 random bytes) and whose link starts with
    /// sequence number `sn`, starting its handshake.
    pub fn new(zid: [u8; 16], sn: u32, now: Duration) -> Runtime {
        let zid = ZenohIdProto::try_from(&zid[..]).expect("16 bytes are a session id");
        let client = Client::new(zid, sn, now);
        Runtime {
            core: Session::new(client.zid()),
            client,
        }
    }

    /// Work the engine, then carry out what it asked for.
    pub fn with<R>(&mut self, now: Duration, f: impl FnOnce(&mut Session) -> R) -> R {
        let result = f(&mut self.core);
        self.pump(now);
        result
    }

    /// The engine, to read.
    pub fn core(&self) -> &Session {
        &self.core
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_connected()
    }

    /// Why the link closed, if it has.
    pub fn closed(&self) -> Option<&crate::link::Closed> {
        self.client.closed()
    }

    /// Read a batch that arrived.
    pub fn receive(&mut self, batch: &[u8], now: Duration) {
        self.client.receive(batch, now);
        self.pump(now);
    }

    /// Keep the link alive and end gets whose time is up. Call it by [`Runtime::next_deadline`].
    pub fn tick(&mut self, now: Duration) {
        self.client.tick(now);
        self.pump(now);
    }

    pub fn next_deadline(&self) -> Duration {
        self.client.next_deadline()
    }

    /// Close the link.
    pub fn close(&mut self, now: Duration) {
        self.client.close(now);
        self.pump(now);
    }

    /// The next batch to send.
    pub fn poll_output(&mut self) -> Option<Vec<u8>> {
        self.client.poll_output()
    }

    /// The engine's next notice.
    pub fn poll_notice(&mut self) -> Option<Notice> {
        self.core.poll_notice()
    }

    /// Hand the engine's commands to the client and the client's events to the engine, until
    /// neither has any. The client delivers locally, so one can lead to the other.
    fn pump(&mut self, now: Duration) {
        loop {
            let mut busy = false;
            while let Some(command) = self.core.poll_command() {
                self.client.execute(command, now);
                busy = true;
            }
            while let Some(event) = self.client.poll_event() {
                self.core.handle(event);
                busy = true;
            }
            if !busy {
                self.client.send(now);
                return;
            }
        }
    }
}
