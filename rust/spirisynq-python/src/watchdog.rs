//! Wall-clock limits for Python's synchronous delivery steps. Only injection needs the GIL.
//! Nested calls keep the outer deadline while the driver services another request.

use std::ffi::c_long;
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pyo3::exceptions::{PyTimeoutError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

use crate::hooks::lock;

#[derive(Clone, Copy, PartialEq)]
enum Policy {
    Inject,
    Abort,
    ReturnOnly,
}

// The stable C API uses unsigned long for the id. PyO3 declares SetAsyncExc with
// c_long, which has the same width. Preserve the bit pattern across the boundary.
#[allow(unsafe_code)]
fn thread_id(_py: Python<'_>) -> c_long {
    // SAFETY: the Python token proves this thread is attached to the interpreter.
    unsafe { pyo3::ffi::PyThread_get_thread_ident() as c_long }
}

#[allow(unsafe_code)]
fn set_timeout(py: Python<'_>, thread: c_long, inject: bool) {
    let exception = if inject {
        py.get_type::<PyTimeoutError>().as_ptr()
    } else {
        std::ptr::null_mut()
    };
    // SAFETY: attached to CPython, with a live thread id recorded by run. TimeoutError
    // is a built-in exception class. SetAsyncExc borrows it, or clears on null.
    unsafe {
        pyo3::ffi::PyThreadState_SetAsyncExc(thread, exception);
    }
}

struct Step {
    start: Instant,
    label: String,
    thread: c_long,
    injected: bool,
}

#[derive(Default)]
struct State {
    active: Vec<Step>,
    stopped: bool,
    sleeping: bool,
}

#[derive(Default)]
struct Monitor {
    state: Mutex<State>,
    wake: Condvar,
}

fn remaining(label: &str, limit: Duration, elapsed: Duration) -> Duration {
    if elapsed >= limit {
        let _ = writeln!(
            std::io::stderr(),
            "SpiriSynq: {label} blocked synchronous delivery for {limit:?}, aborting"
        );
        std::process::abort();
    }
    limit - elapsed
}

impl Monitor {
    fn watch(&self, limit: Duration, policy: Policy) {
        let mut state = lock(&self.state);
        while !state.stopped {
            if let Some(step) = state.active.iter().find(|step| !step.injected) {
                let elapsed = step.start.elapsed();
                if policy == Policy::Inject && elapsed >= limit {
                    let key = (step.start, step.thread);
                    // Never wait for the GIL with the monitor locked. The handler may
                    // already have returned and a new call may be on the same thread.
                    drop(state);
                    Python::try_attach(|py| {
                        let mut state = lock(&self.state);
                        if let Some(active) =
                            state.active.iter_mut().find(|s| (s.start, s.thread) == key)
                        {
                            active.injected = true;
                            set_timeout(py, active.thread, true);
                        }
                    });
                    state = lock(&self.state);
                    continue;
                }
                let left = remaining(&step.label, limit, elapsed);
                state = self
                    .wake
                    .wait_timeout(state, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            } else {
                state.sleeping = true;
                state = self
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                state.sleeping = false;
            }
        }
    }
}

/// One watchdog per session, shared by all synchronous callbacks on its delivery thread.
#[pyclass(frozen, module = "SpiriSynq._core")]
pub struct HandlerWatchdog {
    monitor: Arc<Monitor>,
    soft: Duration,
    hard: Duration,
    policy: Policy,
}

#[pymethods]
impl HandlerWatchdog {
    #[new]
    #[pyo3(signature = (timeout, cutoff, policy="inject"))]
    fn new(timeout: f64, cutoff: f64, policy: &str) -> PyResult<Self> {
        let policy = match policy {
            "inject" => Policy::Inject,
            "abort" => Policy::Abort,
            "return-only" => Policy::ReturnOnly,
            _ => {
                return Err(PyValueError::new_err(
                    "handler_policy must be inject, abort or return-only",
                ));
            }
        };
        let duration =
            |s| Duration::try_from_secs_f64(s).map_err(|e| PyValueError::new_err(e.to_string()));
        let soft = duration(timeout)?;
        let hard = duration(cutoff)?;
        if soft.is_zero() || (policy != Policy::ReturnOnly && soft >= hard) {
            return Err(PyValueError::new_err(
                "require 0 < handler_timeout < handler_cutoff",
            ));
        }
        let monitor = Arc::new(Monitor::default());
        if policy != Policy::ReturnOnly {
            let worker = monitor.clone();
            std::thread::Builder::new()
                .name("SpiriSynq watchdog".into())
                .spawn(move || worker.watch(hard, policy))?;
        }
        Ok(Self {
            monitor,
            soft,
            hard,
            policy,
        })
    }

    #[pyo3(signature = (label, function, /, *args, **kwargs))]
    fn run<'py>(
        &self,
        label: String,
        function: &Bound<'py, PyAny>,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = function.py();
        let thread = thread_id(py);
        let start = {
            let mut state = lock(&self.monitor.state);
            let start = Instant::now();
            state.active.push(Step {
                start,
                label,
                thread,
                injected: false,
            });
            // If already waiting on an earlier deadline, let it wake up then.
            if state.sleeping {
                self.monitor.wake.notify_one();
            }
            start
        };
        let result = function.call(args, kwargs);
        let mut state = lock(&self.monitor.state);
        let index = state
            .active
            .iter()
            .rposition(|s| s.start == start && s.thread == thread)
            .unwrap();
        let step = state.active.remove(index);
        let elapsed = start.elapsed();
        drop(state);
        if step.injected {
            // Native code can return to us before executing a Python checkpoint.
            // Never leave an undelivered exception pending on a reused delivery thread.
            set_timeout(py, thread, false);
        }
        let label = step.label;
        if self.policy == Policy::Abort {
            remaining(&label, self.hard, elapsed);
        }
        if elapsed > self.soft {
            return Err(PyTimeoutError::new_err(format!(
                "{label} blocked synchronous delivery for {elapsed:?} (limit {:?})",
                self.soft
            )));
        }
        result
    }
}

impl Drop for HandlerWatchdog {
    fn drop(&mut self) {
        lock(&self.monitor.state).stopped = true;
        self.monitor.wake.notify_one();
    }
}
