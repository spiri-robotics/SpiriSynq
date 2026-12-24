//! Runs the SpiriSynq engine ([`spirisynq_core::Session`]) over a zenoh session.
//!
//! A [`Node`] owns a zenoh session and an engine. The binding works the engine through
//! [`Node::with`] and takes its [`Notice`]s from [`Node::notices`]. Uncontended RPC callbacks can hand events
//! straight to the engine. Other events and any resulting transport I/O run on the driver.
//!
//! Shared memory: zenoh is built with `shared-memory`, so it moves large messages between
//! processes on one machine through shared memory by itself (`transport/shared_memory` in the
//! zenoh config). Payloads that arrive are [`ZenohBytes`] wrapped in a
//! [`Payload`](spirisynq_core::Payload), shared memory included, and go back out as the same
//! buffer. [`Node::alloc_shm`] gives a binding a shared-memory buffer to write a payload into.

#![forbid(unsafe_code)]

mod net;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

pub use net::{Contiguous, ZenohBytes, is_timeout, zenoh_qos};
use spirisynq_core::{Notice, RequestId, Session, Zid};
pub use zenoh;
use zenoh::Wait;
use zenoh::shm::{ShmProviderState, ZShmMut};

use crate::net::{Input, Net, Step};

struct State {
    core: Session,
    net: Net,
}

impl State {
    /// Carry out every command the engine has, then pass on its notices.
    fn flush(&mut self) {
        while let Some(command) = self.core.poll_command() {
            self.net.execute(command);
        }
        self.notify();
    }

    fn notify(&mut self) {
        while let Some(notice) = self.core.poll_notice() {
            self.net.notify(notice);
        }
    }
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Shared) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

type DriverCallback = dyn Fn(&Progress) + Send + Sync;

/// All callbacks share this admission point. Count a queued input until the driver
/// owns the engine, including the interval between dequeue and acquiring the lock.
struct Inbox {
    state: Weak<Mutex<State>>,
    sender: flume::Sender<Input>,
    pending: AtomicUsize,
    ready: OnceLock<Box<DriverCallback>>,
}

impl Inbox {
    fn queue(&self, input: Input) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        let _ = self.sender.send(input);
    }

    fn rpc(&self, input: Input, eligible: impl FnOnce(&Session) -> bool) {
        // Never block a Zenoh callback on the engine. Local delivery can reenter
        // synchronously while the engine already holds the lock to send a command.
        // A handler can synchronously query the same link. Run it on the
        // native driver so Zenoh can receive that answer while the handler waits.
        if !(self.ready.get().is_some() && matches!(input, Input::Query(..)))
            && let Some(state) = self.state.upgrade()
            && let Ok(mut state) = state.try_lock()
            && self.pending.load(Ordering::Relaxed) == 0
            && eligible(&state.core)
        {
            if let Step::Handle(event) = state.net.event(input) {
                state.core.handle(event);
                // Invalid arguments and wildcard mismatches can generate an error
                // reply or finish. Never issue Zenoh commands from its callback.
                if state.core.has_commands() {
                    self.queue(Input::Flush);
                } else {
                    state.notify();
                    if self.ready.get().is_some() && state.net.has_notices() {
                        self.queue(Input::Flush);
                    }
                }
            }
            return;
        }
        self.queue(input);
    }
}

/// An engine running over a zenoh session.
pub struct Node {
    state: Shared,
    zenoh: zenoh::Session,
    inbox: Arc<Inbox>,
    notices: flume::Receiver<Notice>,
    driver: Option<JoinHandle<()>>,
    progress: Progress,
}

impl Node {
    /// Open a zenoh session with `config` and start an engine on it.
    pub fn open(config: zenoh::Config) -> zenoh::Result<Node> {
        let zenoh = zenoh::open(config).wait()?;
        let (sender, inputs) = flume::unbounded();
        let (notify, notices) = flume::unbounded();
        let zid = Zid(zenoh.zid().to_string());
        let state = Arc::new_cyclic(|weak| {
            Mutex::new(State {
                core: Session::new(zid),
                net: Net::new(
                    zenoh.clone(),
                    Arc::new(Inbox {
                        state: weak.clone(),
                        sender,
                        pending: AtomicUsize::new(0),
                        ready: OnceLock::new(),
                    }),
                    notify,
                ),
            })
        });
        let inbox = lock(&state).net.inbox.clone();
        let progress = Progress {
            state: state.clone(),
            inputs,
        };
        let driven = progress.clone();
        let driver = std::thread::Builder::new()
            .name("spirisynq".into())
            .spawn(move || driven.drive())?;
        Ok(Node {
            state,
            zenoh,
            inbox,
            notices,
            driver: Some(driver),
            progress,
        })
    }

    /// Hand delivery to a binding on the first wakeup. The binding drains the
    /// notices, then calls Progress::advance until the driver stops.
    pub fn on_ready(&self, ready: impl Fn(&Progress) + Send + Sync + 'static) -> bool {
        self.inbox.ready.set(Box::new(ready)).is_ok()
    }

    /// Whether joining the driver can require the binding's runtime lock.
    pub fn has_driver_callback(&self) -> bool {
        self.inbox.ready.get().is_some()
    }

    /// Hook workers can wake delivery without retaining the node.
    pub fn waker(&self) -> impl Fn() + Send + Sync + use<> {
        let inbox = Arc::downgrade(&self.inbox);
        move || {
            if let Some(inbox) = inbox.upgrade()
                && inbox.ready.get().is_some()
            {
                inbox.queue(Input::Flush);
            }
        }
    }

    /// Only the driver may consume its inbox while waiting in a nested callback.
    pub fn progress(&self) -> Option<Progress> {
        self.on_driver().then(|| self.progress.clone())
    }

    /// Is this the driver thread?
    pub fn on_driver(&self) -> bool {
        self.driver
            .as_ref()
            .is_some_and(|t| t.thread().id() == std::thread::current().id())
    }

    /// Work the engine, then carry out what it asked for. Don't call [`Node::with`] from inside
    /// `f`: the engine is locked while `f` runs.
    pub fn with<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        let mut state = lock(&self.state);
        let result = f(&mut state.core);
        state.flush();
        if self.has_driver_callback() && state.net.has_notices() {
            self.inbox.queue(Input::Flush);
        }
        result
    }

    /// Start an RPC and optionally route its replies to a private receiver. Register
    /// it under the engine lock before sending the get, even for local responders.
    pub fn call<E>(
        &self,
        start: impl FnOnce(&mut Session) -> Result<(RequestId, bool), E>,
    ) -> Result<(RequestId, Option<flume::Receiver<Notice>>), E> {
        let mut state = lock(&self.state);
        let result =
            start(&mut state.core).map(|(id, direct)| (id, direct.then(|| state.net.route(id))));
        state.flush();
        result
    }

    /// The engine's notices, in order, apart from privately routed replies.
    pub fn notices(&self) -> &flume::Receiver<Notice> {
        &self.notices
    }

    /// This node's zenoh session, for whatever the engine doesn't do.
    pub fn zenoh(&self) -> &zenoh::Session {
        &self.zenoh
    }

    /// This node's session id, as the engine writes it.
    pub fn zid(&self) -> Zid {
        lock(&self.state).core.zid().clone()
    }

    /// A shared-memory buffer of `len` bytes, to write a payload into and send as a
    /// [`ZenohBytes`] without copying it. `None` when this box has no shared memory for zenoh to
    /// use, when none is left, or when zenoh's provider has not opened within one second. The
    /// first two do not change; the third does, so a caller that needs a buffer asks again.
    /// [`Node::shm_state`] says which of the three it was.
    pub fn alloc_shm(&self, len: usize) -> Option<ZShmMut> {
        // zenoh opens its provider lazily, on first use, and 1.10 lets a caller wait for that
        // (zenoh.io/blog/2026-08-17-zenoh-1.10). This waits with a bound instead: a box with no
        // shared memory to give never finishes opening, and the binding must answer rather than
        // hang there. Each check here leaves zenoh's own state alone, so asking again works.
        let mut state = self.zenoh.get_shm_provider();
        for _ in 0..1000 {
            if !matches!(state, ShmProviderState::Initializing(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
            state = self.zenoh.get_shm_provider();
        }
        state.into_option()?.alloc(len).wait().ok()
    }

    /// Why [`Node::alloc_shm`] answered as it did, in zenoh's own words: `Ready(..)` once a
    /// provider exists; `Disabled`, `Error` or `Initializing(..)` when there is none. A box with no
    /// shared memory zenoh can write sits at `Error` or `Disabled` for the session's life, so
    /// asking again changes nothing; an opening still going is `Initializing(..)`.
    pub fn shm_state(&self) -> String {
        format!("{:?}", self.zenoh.get_shm_provider())
    }

    /// Stop the engine and close the zenoh session. Dropping the node does the same.
    pub fn close(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(driver) = self.driver.take() {
            self.inbox.queue(Input::Stop);
            driver.join().expect("the driver doesn't panic");
            lock(&self.state).net.clear();
            net::report("closing the zenoh session", self.zenoh.close().wait());
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A short-lived handle for a handler waiting on its own session.
#[derive(Clone)]
pub struct Progress {
    state: Shared,
    inputs: flume::Receiver<Input>,
}

impl Progress {
    fn process(&self, input: Input) -> bool {
        let mut state = lock(&self.state);
        let State { core, net } = &mut *state;
        match net.event(input) {
            Step::Handle(event) => core.handle(event),
            Step::Skip => {}
            // Keep Stop counted, so final callbacks on close cannot reenter.
            Step::Stop => return false,
        }
        net.inbox.pending.fetch_sub(1, Ordering::Relaxed);
        state.flush();
        true
    }

    /// Progress an operation started by a callback on this driver.
    pub fn wait(&self, timeout: Duration) {
        if let Ok(input) = self.inputs.recv_timeout(timeout)
            && !self.process(input)
        {
            // The outer driver loop still needs its stop signal.
            let _ = lock(&self.state).net.inbox.sender.send(Input::Stop);
        }
    }

    /// Wait for input and process it outside the binding's runtime lock.
    /// Return false when the node closes.
    pub fn advance(&self) -> bool {
        let input = self.inputs.recv().expect("the driver owns an inbox sender");
        // Apply already waiting changes before invoking the binding. Its
        // per-object strands collapse stale field changes at call barriers.
        std::iter::once(input)
            .chain(self.inputs.try_iter())
            .take(1024)
            .all(|input| self.process(input))
    }

    fn drive(&self) {
        let inbox = lock(&self.state).net.inbox.clone();
        while self.advance() {
            if let Some(ready) = inbox.ready.get() {
                return ready(self);
            }
        }
    }
}
