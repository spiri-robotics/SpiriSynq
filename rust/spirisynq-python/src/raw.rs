//! zenoh without the engine: puts, subscribers and gets with no object behind them, and
//! scouting. The `synq` command line uses them to watch the network and poke at it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, UNIX_EPOCH};

use pyo3::exceptions::{PyOverflowError, PyStopIteration, PyValueError};
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedBytes;
use pyo3::types::PyBytes;
use spirisynq_zenoh::zenoh::bytes::ZBytes;
use spirisynq_zenoh::zenoh::config::WhatAmIMatcher;
use spirisynq_zenoh::zenoh::handlers::{FifoChannel, FifoChannelHandler, IntoHandler};
use spirisynq_zenoh::zenoh::pubsub::Subscriber;
use spirisynq_zenoh::zenoh::qos::CongestionControl;
use spirisynq_zenoh::zenoh::query::{ConsolidationMode, QueryTarget, Reply, ReplyKeyExpr};
use spirisynq_zenoh::zenoh::sample::Sample as ZSample;
use spirisynq_zenoh::zenoh::scouting::Hello;
use spirisynq_zenoh::zenoh::{self, Wait};

use crate::hooks::lock;
use crate::{err, seconds, zerr};

/// Zenoh retains the immutable Python bytes until the last transport reference drops.
/// PyO3 snapshots bytearrays when extracting PyBackedBytes.
pub(crate) fn outgoing(bytes: PyBackedBytes) -> ZBytes {
    bytes::Bytes::from_owner(bytes).into()
}

/// A sample or a reply, as zenoh carries it.
#[pyclass(frozen, module = "SpiriSynq._core")]
pub struct Message {
    /// Its key.
    #[pyo3(get)]
    key: String,
    #[pyo3(get)]
    payload: Py<PyBytes>,
    /// Its zenoh encoding, such as `application/yaml`.
    #[pyo3(get)]
    encoding: String,
    #[pyo3(get)]
    attachment: Option<Py<PyBytes>>,
    /// When it was sent, in seconds since the Unix epoch, if it carries a timestamp.
    #[pyo3(get)]
    timestamp: Option<f64>,
    /// False for an error reply.
    #[pyo3(get)]
    ok: bool,
}

impl Message {
    fn of(py: Python<'_>, sample: &ZSample) -> Self {
        let time = sample.timestamp().map(|t| t.get_time().to_system_time());
        let since = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        Message {
            key: sample.key_expr().to_string(),
            payload: PyBytes::new(py, &sample.payload().to_bytes()).unbind(),
            encoding: sample.encoding().to_string(),
            attachment: sample
                .attachment()
                .map(|a| PyBytes::new(py, &a.to_bytes()).unbind()),
            timestamp: since.map(|d| d.as_secs_f64()),
            ok: true,
        }
    }

    /// An error reply, which has no key.
    fn error(py: Python<'_>, e: &zenoh::query::ReplyError) -> Self {
        Message {
            key: String::new(),
            payload: PyBytes::new(py, &e.payload().to_bytes()).unbind(),
            encoding: e.encoding().to_string(),
            attachment: None,
            timestamp: None,
            ok: false,
        }
    }
}

/// How long to wait at a time, so Python can handle signals, such as Ctrl-C, meanwhile.
const SLICE: Duration = Duration::from_millis(100);

/// Wait for the next item, until `deadline` if given: `Ok(None)` if none came in time, and
/// `Err(())` once the channel is closed. Raises if a signal handler does.
fn wait<T: Send>(
    py: Python<'_>,
    receive: impl Fn(Duration) -> Result<Option<T>, ()> + Sync,
    deadline: Option<Instant>,
) -> PyResult<Result<Option<T>, ()>> {
    loop {
        let now = Instant::now();
        let slice = deadline.map_or(SLICE, |d| SLICE.min(d.saturating_duration_since(now)));
        match py.detach(|| receive(slice)) {
            Ok(Some(item)) => return Ok(Ok(Some(item))),
            Ok(None) if deadline.is_some_and(|d| Instant::now() >= d) => return Ok(Ok(None)),
            Ok(None) => py.check_signals()?,
            Err(_) => return Ok(Err(())),
        }
    }
}

/// A reusable publisher on the node's session. An in-flight put can finish after close.
#[pyclass(frozen, module = "SpiriSynq._core")]
pub struct Publisher {
    node: Weak<crate::Inner>,
    publisher: Mutex<Option<Arc<zenoh::pubsub::Publisher<'static>>>>,
}

impl Publisher {
    pub(crate) fn declare(
        node: &crate::Node,
        key: &str,
        qos: spirisynq_core::Qos,
        block: Option<bool>,
    ) -> PyResult<Self> {
        let (priority, reliability, congestion) = spirisynq_zenoh::zenoh_qos(qos);
        let congestion = match block {
            Some(true) => CongestionControl::Block,
            Some(false) => CongestionControl::Drop,
            None => congestion,
        };
        let publisher = node
            .zenoh()?
            .declare_publisher(key.to_owned())
            .priority(priority)
            .reliability(reliability)
            .congestion_control(congestion)
            .wait()
            .map_err(zerr)?;
        Ok(Self {
            node: Arc::downgrade(&node.inner),
            publisher: Mutex::new(Some(Arc::new(publisher))),
        })
    }
}

#[pymethods]
impl Publisher {
    /// Publish a sample. A congested transport can wait without holding the GIL.
    #[pyo3(signature = (payload, encoding="application/yaml", attachment=None))]
    fn put(
        &self,
        py: Python<'_>,
        payload: PyBackedBytes,
        encoding: &str,
        attachment: Option<PyBackedBytes>,
    ) -> PyResult<()> {
        let publisher = lock(&self.publisher)
            .clone()
            .ok_or_else(|| err("closed".into()))?;
        if !self.node.upgrade().is_some_and(|n| lock(&n.node).is_some()) {
            return Err(err("closed".into()));
        }
        py.detach(|| {
            let mut put = publisher
                .put(outgoing(payload))
                .encoding(encoding.to_owned());
            if let Some(a) = attachment {
                put = put.attachment(outgoing(a));
            }
            put.wait().map_err(zerr)
        })
    }

    /// Stop publishing. Does nothing if already stopped.
    fn close(&self) {
        drop(lock(&self.publisher).take());
    }
}

#[derive(Clone)]
enum Queue {
    Fifo(FifoChannelHandler<ZSample>),
    Stream(flume::Receiver<ZSample>, Arc<AtomicBool>),
}

impl Queue {
    fn recv(&self, timeout: Duration) -> Result<Option<ZSample>, ()> {
        match self {
            Self::Fifo(channel) => channel.recv_timeout(timeout).map_err(|_| ()),
            Self::Stream(channel, _) => match channel.recv_timeout(timeout) {
                Ok(s) => Ok(Some(s)),
                Err(flume::RecvTimeoutError::Timeout) => Ok(None),
                Err(flume::RecvTimeoutError::Disconnected) => Err(()),
            },
        }
    }
}

/// A subscriber: what's put on the keys its key expression matches.
#[pyclass(frozen, module = "SpiriSynq._core")]
pub struct Watch(Mutex<Option<Subscriber<Queue>>>);

impl Watch {
    pub(crate) fn declare(
        zenoh: &zenoh::Session,
        key: &str,
        capacity: Option<usize>,
    ) -> PyResult<Self> {
        let builder = zenoh.declare_subscriber(key);
        let subscriber = match capacity {
            None => {
                let (callback, receiver) = FifoChannel::default().into_handler();
                builder.with((callback, Queue::Fifo(receiver))).wait()
            }
            Some(0) => return Err(PyValueError::new_err("capacity must be positive")),
            Some(size) => {
                let (sender, receiver) = flume::bounded(size);
                let overflow = Arc::new(AtomicBool::new(false));
                let queue = Queue::Stream(receiver, overflow.clone());
                // Disconnect on the first loss. The reader gets the intact prefix, then
                // an explicit error even if the dropped sample was the last one.
                let sender = Mutex::new(Some(sender));
                let callback = move |sample| {
                    let mut tx = lock(&sender);
                    if tx.as_ref().is_some_and(|t| t.try_send(sample).is_err()) {
                        overflow.store(true, Ordering::Release);
                        tx.take();
                    }
                };
                builder.with((callback, queue)).wait()
            }
        };
        Ok(Watch(Mutex::new(Some(subscriber.map_err(zerr)?))))
    }
}

#[pymethods]
impl Watch {
    /// The next sample, or `None` if none came within `timeout` seconds. Waits for ever without
    /// a timeout. Raises `SynqError` once the watch or its node is closed.
    #[pyo3(signature = (timeout=None))]
    fn recv(&self, py: Python<'_>, timeout: Option<f64>) -> PyResult<Option<Message>> {
        let deadline = seconds(timeout)?.map(|t| Instant::now() + t);
        // A clone of the channel, so `close` doesn't wait for a `recv` to finish.
        let channel = {
            let subscriber = lock(&self.0);
            let subscriber = subscriber.as_ref().ok_or_else(|| err("closed".into()))?;
            subscriber.handler().clone()
        };
        match wait(py, |t| channel.recv(t), deadline)? {
            Ok(sample) => Ok(sample.map(|s| Message::of(py, &s))),
            Err(()) if matches!(channel, Queue::Stream(_, ref lost) if lost.load(Ordering::Acquire)) => {
                Err(PyOverflowError::new_err(
                    "watch overflowed, open a new watch",
                ))
            }
            Err(()) => Err(err("closed".into())),
        }
    }

    /// Stop watching. Does nothing if already stopped.
    fn close(&self) {
        drop(lock(&self.0).take());
    }
}

/// The replies to a get, as they come: iterate over it. Error replies come as messages that
/// aren't `ok`. It ends when every queryable has answered, or at the get's timeout.
#[pyclass(frozen, module = "SpiriSynq._core")]
pub struct Replies(FifoChannelHandler<Reply>);

impl Replies {
    pub(crate) fn get(
        zenoh: &zenoh::Session,
        key: &str,
        parameters: &str,
        payload: Option<(PyBackedBytes, &str)>,
        timeout: Duration,
    ) -> PyResult<Self> {
        let mut get = zenoh
            .get(format!("{key}?{parameters}"))
            .target(QueryTarget::All)
            .consolidation(ConsolidationMode::None)
            // An owner answers a state fetch on each field's own key.
            .accept_replies(ReplyKeyExpr::Any)
            .timeout(timeout);
        if let Some((payload, encoding)) = payload {
            get = get.payload(outgoing(payload)).encoding(encoding.to_owned());
        }
        Ok(Replies(get.wait().map_err(zerr)?))
    }
}

#[pymethods]
impl Replies {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&self, py: Python<'_>) -> PyResult<Message> {
        loop {
            let Ok(Some(reply)) = wait(py, |t| self.0.recv_timeout(t).map_err(|_| ()), None)?
            else {
                return Err(PyStopIteration::new_err(()));
            };
            // zenoh's own word that the get timed out ends it, as the channel closing does.
            if spirisynq_zenoh::is_timeout(&reply) {
                continue;
            }
            return Ok(match reply.result() {
                Ok(sample) => Message::of(py, sample),
                Err(e) => Message::error(py, e),
            });
        }
    }
}

pub(crate) fn put(
    zenoh: &zenoh::Session,
    key: &str,
    payload: PyBackedBytes,
    encoding: &str,
    attachment: Option<PyBackedBytes>,
) -> PyResult<()> {
    let mut put = zenoh
        .put(key, outgoing(payload))
        .encoding(encoding.to_owned());
    if let Some(attachment) = attachment {
        put = put.attachment(outgoing(attachment));
    }
    put.wait().map_err(zerr)
}

fn hello(hello: &Hello) -> (String, String, Vec<String>) {
    let locators = hello.locators().iter().map(ToString::to_string).collect();
    (
        hello.zid().to_string(),
        hello.whatami().to_string(),
        locators,
    )
}

/// Scout for zenoh nodes for `timeout` seconds, by multicast as `config` says (zenoh's JSON5
/// configuration). `what` is the kinds of node to look for, such as `router|peer`. Each node
/// found is `(zid, kind, locators)`.
#[pyfunction]
#[pyo3(signature = (what, timeout, config="{}"))]
pub(crate) fn scout(
    py: Python<'_>,
    what: &str,
    timeout: f64,
    config: &str,
) -> PyResult<Vec<(String, String, Vec<String>)>> {
    let matcher: WhatAmIMatcher = what
        .parse()
        .map_err(|()| PyValueError::new_err(format!("can't scout for `{what}`")))?;
    let config = zenoh::Config::from_json5(config).map_err(zerr)?;
    let deadline = Instant::now() + seconds(Some(timeout))?.unwrap_or_default();
    let scout = zenoh::scout(matcher, config).wait();
    let scout = scout.map_err(zerr)?;
    let mut found = Vec::new();
    while let Ok(Some(h)) = wait(
        py,
        |t| scout.recv_timeout(t).map_err(|_| ()),
        Some(deadline),
    )? {
        found.push(hello(&h));
    }
    scout.stop();
    Ok(found)
}
