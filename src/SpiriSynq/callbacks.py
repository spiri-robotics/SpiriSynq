"""`@on_change.owner` and `@on_change.mirror`: methods that run when a field changes.

```python
@on_change.owner("current_a")
def track_peak(self, value: float) -> None: ...
```

A callback watching several fields is also given the one that changed, as `field`.

Also SpiriSynq's way of running `async def` signal handlers, which psygnal leaves to a program
(`AsyncHandlers`): started as a task on the loop emitting the signal, or run to the end in an
event loop of their own on a thread without one.
"""

from __future__ import annotations

import asyncio
import inspect
import threading
from collections.abc import Callable, Coroutine

from loguru import logger
from psygnal import _async as psygnal_async

from SpiriSynq.session import _running_loop


class OnChange:
    """A method run on the owner, or on each mirror, when one of its fields changes."""

    def __init__(self, side: str, fields: tuple[str, ...], func: Callable):
        if not fields:
            raise TypeError(f"@on_change.{side} needs at least one field")
        if inspect.iscoroutinefunction(func):
            # A mirror callback's sets stay on that copy only for its turn; an `async def` one
            # would run on after it, and send them to the owner instead.
            raise TypeError(
                f"@on_change.{side} {func.__qualname__}: a field callback can't be async def; "
                f"connect an async handler to the field's signal instead"
            )
        self.side = side
        self.fields = fields
        self.func = func
        self.name = getattr(func, "__name__", "callback")

    def __set_name__(self, owner, name):
        self.name = name

    def __get__(self, obj, objtype=None):
        if obj is None:
            return self
        return self.func.__get__(obj, objtype)

    def run(self, obj, field: str, value) -> None:
        if len(self.fields) > 1:
            self.func(obj, value, field=field)
        else:
            self.func(obj, value)


class on_change:  # noqa: N801 - used as a decorator namespace: @on_change.owner(...)
    """Decorators for field callbacks: `@on_change.owner(*fields)`, `@on_change.mirror(*fields)`."""

    @staticmethod
    def owner(*fields: str) -> Callable[[Callable], OnChange]:
        """Run on the owner each time one of `fields` changes, however it changed. Fields it
        sets are published."""
        return lambda func: OnChange("owner", fields, func)

    @staticmethod
    def mirror(*fields: str) -> Callable[[Callable], OnChange]:
        """Run on each mirror each time a new value of one of `fields` arrives. Fields it sets
        change only that mirror's copy."""
        return lambda func: OnChange("mirror", fields, func)


# --- async signal handlers -----------------------------------------------------------------

_tasks: set[asyncio.Task] = set()  # started handlers, kept until done: a loop holds tasks weakly


class AsyncHandlers(psygnal_async._AsyncBackend):
    """Runs psygnal's `async def` handlers as SpiriSynq delivers changes: see `start`."""

    def __init__(self):
        super().__init__("spirisynq")
        self._running = threading.Event()
        self._running.set()  # nothing to start: each handler runs where it's emitted

    @property
    def running(self) -> threading.Event:
        return self._running

    def put(self, item) -> None:
        callback, args = item
        func = callback.dereference()
        if func is not None:
            start(func(*args))

    async def run(self) -> None:
        """Nothing to run: psygnal's own backends run a loop of their own here."""

    def close(self) -> None:
        """Put the running flag down. psygnal 0.17 asks every backend to close; psygnal 0.15.1
        never calls this. Nothing is queued here and no task of ours is left: a handler ran on the
        thread that emitted it."""
        self._running.clear()


def install_async_handlers() -> None:
    """Give psygnal SpiriSynq's way to run async handlers, unless the program gave it one."""
    if psygnal_async.get_async_backend() is None:
        psygnal_async._ASYNC_BACKEND = AsyncHandlers()


def start(coroutine: Coroutine) -> None:
    """Start an async handler: as a task on this thread's running loop, beside what comes next,
    or, with none running, to the end in an event loop of its own."""
    loop = _running_loop()
    if loop is None:
        runner = asyncio.new_event_loop()
        try:
            runner.run_until_complete(coroutine)
        finally:
            runner.close()
        return
    task = loop.create_task(coroutine)
    _tasks.add(task)
    task.add_done_callback(_finished)


def _finished(task: asyncio.Task) -> None:
    _tasks.discard(task)
    if not task.cancelled() and (error := task.exception()) is not None:
        logger.opt(exception=error).error("an async signal handler failed")
