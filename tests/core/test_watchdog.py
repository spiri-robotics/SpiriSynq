"""A blocked Python thread cannot be responsible for enforcing its own deadline."""

import os
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

from SpiriSynq import _core


def test_watchdog():
    for bad in (-1, float("inf"), 0, 1):
        with pytest.raises(ValueError):
            _core.HandlerWatchdog(bad, 1)
    assert _core.HandlerWatchdog(0.1, 1, "abort").run("quick", int, "7") == 7
    guard = _core.HandlerWatchdog(0.02, 0.5)
    assert guard.run("outer", guard.run, "inner", int, "42") == 42
    with pytest.raises(TimeoutError, match="slow"):
        guard.run("slow", threading.Event().wait, 0.05)
    # No step active past the previous hard deadline. Re-arm the idle watcher.
    threading.Event().wait(0.6)
    assert guard.run("again", dict, x=1) == {"x": 1}


def test_native_watchdog_aborts_even_when_python_holds_the_gil():
    code = """
import sys
from SpiriSynq import _core
if sys.platform != 'win32':
    import resource
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
def stuck():
    sys.setswitchinterval(60)
    while True:
        pass
_core.HandlerWatchdog(0.02, 0.05, "abort").run("stuck", stuck)
"""
    env = os.environ.copy()
    if sys.platform == "linux" and (profile := env.get("LLVM_PROFILE_FILE")):
        # SIGABRT skips LLVM's normal exit hook. Map this child's counters to disk.
        env["LLVM_PROFILE_FILE"] = str(Path(profile).with_name("rust-%p-watchdog%c.profraw"))
    result = subprocess.run([sys.executable, "-c", code], capture_output=True, timeout=10, env=env)
    if sys.platform != "win32":
        assert result.returncode == -signal.SIGABRT
    assert b"stuck blocked synchronous delivery for 50ms" in result.stderr


def test_injection_is_scoped_to_one_step():
    with pytest.raises(ValueError, match="handler_policy"):
        _core.HandlerWatchdog(0.1, 0.2, "unknown")
    guard = _core.HandlerWatchdog(0.02, 0.05)
    caught = []

    def busy():
        def work():
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline:
                pass

        try:
            work()
        except TimeoutError:
            caught.append(True)
            return 42

    # Even a handler that swallows the injected error can't publish a late result.
    with pytest.raises(TimeoutError, match="busy"):
        guard.run("busy", busy)
    assert caught == [True]
    # Native waits can return straight to Rust without processing the pending exception.
    lock = threading.Lock()
    with lock, pytest.raises(TimeoutError, match="native"):
        guard.run("native", lock.acquire, True, 0.09)
    for i in range(100):
        assert guard.run("again", int, i) == i


def test_return_only_lets_the_step_finish():
    guard = _core.HandlerWatchdog(0.01, 0.02, "return-only")
    completed = []

    def slow():
        threading.Event().wait(0.05)
        completed.append(True)

    with pytest.raises(TimeoutError, match="slow"):
        guard.run("slow", slow)
    assert completed == [True]
