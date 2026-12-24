"""`Session`: one connection to the zenoh network, with the SpiriSynq core on it.

Most programs use the default session, `current_session.get()`, opened on first use. Open your
own for a custom zenoh configuration, or to join several networks from one process.

Native callbacks deliver notices inline unless the session has an explicit asyncio loop.
Synchronous handlers hold up delivery. Async methods run as tasks.
"""

from __future__ import annotations

import asyncio
import atexit
import collections
import contextlib
import json
import os
import queue
import socket
import threading
import time
import weakref
from collections.abc import AsyncIterator, Iterator
from pathlib import Path
from typing import TYPE_CHECKING, Any

from loguru import logger

from SpiriSynq import _core
from SpiriSynq.link import check_topic

if TYPE_CHECKING:
    from SpiriSynq.syncable_objects import SyncableObject

_BATCH = 1024  # the most changes a callback reads before handing them out

_REQUEST_NOTICES = (_core.Reply, _core.RequestEnded, _core.Discovered, _core.SchemaFetched)


class _Strand:
    """One object's notices, handled one at a time and in order.

    SpiriSynq is lossy by design: a field's change still waiting here is dropped when a newer
    one for the same field arrives, so a slow handler skips to the latest value. Nothing else is
    dropped: not calls, liveliness or bad data, nor a sample for a field with its own
    `after_receive`, which may build one value from several. Calls and the end of a state fetch
    are barriers: a change waiting before one isn't replaced by a change after it, so a call
    sees what came before it, and a fresh mirror's state is whole when it's ready.

    Each notice waits in a one-item list, emptied when it's handled or dropped. `scheduled` is
    whether a run is queued for delivery; `owner` is the thread handling the
    notices now, if any.
    """

    __slots__ = ("latest", "notices", "owner", "scheduled", "waiting")

    def __init__(self):
        self.notices: collections.deque[list] = collections.deque()
        self.latest: dict[str, list] = {}  # each field's newest change since the last barrier
        self.waiting = 0
        self.owner: threading.Thread | None = None
        self.scheduled = False

    def __bool__(self) -> bool:
        return self.waiting > 0

    def push(self, notice) -> None:
        slot = [notice]
        field = _droppable(notice)
        if field is None:
            if _barrier(notice):
                self.latest.clear()
        else:
            older = self.latest.get(field)
            if older is not None and older[0] is not None:
                older[0] = None
                self.waiting -= 1
            self.latest[field] = slot
        self.notices.append(slot)
        self.waiting += 1

    def pop(self):
        """The next notice to handle, or None."""
        while self.notices:
            slot = self.notices.popleft()
            notice, slot[0] = slot[0], None
            if notice is not None:
                self.waiting -= 1
                return notice
        self.latest.clear()
        return None


def _barrier(notice) -> bool:
    """Whether no change waiting before `notice` may be replaced by one after it."""
    return isinstance(notice, _core.Call | _core.Rehydrated)


def _droppable(notice) -> str | None:
    """The field a notice is a droppable change of, if it is one."""
    if isinstance(notice, _core.Incoming) and not isinstance(notice.data, _core.Sample):
        return notice.path
    return None


def _default_base_topic() -> str:
    if (override := os.getenv("SPIRI_SYNQ_BASE_TOPIC")) is not None:
        return override
    # The host's /etc/hostname, bind-mounted here into containers: a container's own
    # hostname is per container, not per machine.
    try:
        if name := Path("/etc/spirisynq_base_topic").read_text().strip():
            return name
    except OSError:
        pass
    return socket.gethostname()


class _DefaultSession:
    """What `Session.as_default()` returns: enter it to make one session the default.

    Entered without a `with` block - `session.as_default().__enter__()`, as a process that sets
    its session once at start-up writes it - the session stays the default. A generator-based
    context manager runs its `finally` clause as soon as nothing holds the object, and undoes what
    the caller asked for: objects then use an implicitly opened session, on that host's name.
    """

    def __init__(self, session: Session):
        self.session = session
        self.token: Any = None

    def __enter__(self) -> Session:
        self.token = current_session.set(self.session)
        return self.session

    def __exit__(self, *_: object) -> None:
        current_session.reset(self.token)


class Session:
    """A connection to the zenoh network.

    `config` is zenoh's configuration, as a dict or JSON5 text; by default, zenoh's own
    defaults (peer mode, finding peers by multicast). `call_timeout` is how long, in seconds, a
    remote call waits when its method doesn't say.

    Synchronous callbacks and remote methods run on the session's native driver thread.
    Give `loop` to deliver on that asyncio loop instead. The limits on a synchronous
    delivery step are in seconds. Exceeding `handler_timeout` raises TimeoutError on
    return. At `handler_cutoff` the default `handler_policy="inject"` requests a
    TimeoutError in the active thread. It can interrupt application code at an unsafe point.
    Use `"return-only"` to check only at return or `"abort"` to abort the whole process.
    """

    def __init__(
        self,
        config: dict | str | None = None,
        *,
        base_topic: str | None = None,
        call_timeout: float = 10.0,
        handler_timeout: float = 0.1,
        handler_cutoff: float = 0.2,
        handler_policy: str = "inject",
        wasm_timeout: float = 1.0,
        wasm_memory_mib: int = 64,
        loop: asyncio.AbstractEventLoop | None = None,
    ):
        if config is None:
            config = {}
        if isinstance(config, dict):
            config = json.dumps(config)
        self.base_topic = base_topic if base_topic is not None else _default_base_topic()
        self.call_timeout = call_timeout
        self._watchdog = _core.HandlerWatchdog(handler_timeout, handler_cutoff, handler_policy)
        self.node = _core.Node(config, wasm_timeout=wasm_timeout, wasm_memory_mib=wasm_memory_mib)
        from SpiriSynq.callbacks import install_async_handlers

        install_async_handlers()
        self._lock = threading.RLock()
        self._objects: weakref.WeakValueDictionary[_core.ObjectId, SyncableObject] = (
            weakref.WeakValueDictionary()
        )
        self._requests: dict[_core.RequestId, queue.SimpleQueue] = collections.defaultdict(
            queue.SimpleQueue
        )
        self._discarding: set[_core.RequestId] = set()
        self._reply_waiters: dict[
            _core.RequestId, tuple[asyncio.AbstractEventLoop, asyncio.Event]
        ] = {}
        self._strands: dict[_core.ObjectId, _Strand] = {}
        self._delivered = threading.Condition(self._lock)
        self._waiting = 0  # threads in `wait`, handling a strand's notices themselves
        self._closed = threading.Event()
        self.loop = loop
        self._warned_off_loop = False
        self._delivery_ident: int | None = None
        session = weakref.ref(self)

        def ready():
            current = session()
            if current is not None and not current._closed.is_set():
                current._delivery_ident = threading.get_ident()
                try:
                    current._receive(0)
                finally:
                    current._delivery_ident = None

        self.node.on_ready(ready)
        _live.add(self)
        logger.debug(f"opened session {self.node.zid}")

    @property
    def zid(self) -> str:
        """This session's zenoh id."""
        return self.node.zid

    def as_default(self) -> _DefaultSession:
        """Make this the session objects use when they aren't given one, inside the block."""
        return _DefaultSession(self)

    def resolve_topic(self, topic: str) -> str:
        """`topic` with a leading `.` chunk replaced by the base topic, checked.

        `./camera` is `<base_topic>/camera`. `ValueError` if the result isn't a topic.
        """
        chunks = topic.split("/")
        if chunks[0] == ".":
            chunks[0] = self.base_topic
        resolved = "/".join(chunks)
        try:
            return check_topic(resolved)
        except ValueError:
            raise ValueError(
                f"Invalid topic {topic!r}: '.' is only allowed as the first chunk, and a topic "
                f"has no empty chunks, '..', or any of '*$?#'"
            ) from None

    # --- objects --------------------------------------------------------------------------

    def _register(self, open_object, obj: SyncableObject) -> _core.ObjectId:
        """Open an object in the core with `open_object()`, and route its notices to `obj`."""
        with self._lock:
            object_id = open_object()
            self._objects[object_id] = obj
        return object_id

    def _object(self, object_id: _core.ObjectId) -> SyncableObject | None:
        with self._lock:
            return self._objects.get(object_id)

    def _forget(self, object_id: _core.ObjectId) -> None:
        with self._lock:
            self._objects.pop(object_id, None)
            self._strands.pop(object_id, None)
        with contextlib.suppress(_core.SynqError):
            self.node.close_object(object_id)

    # --- requests -------------------------------------------------------------------------

    def _request_queue(self, request: _core.RequestId) -> queue.SimpleQueue:
        with self._lock:
            return self._requests[request]

    def _post_reply(self, notice) -> None:
        request = notice.request
        with self._lock:
            if request in self._discarding:
                if isinstance(notice, _core.RequestEnded):
                    self._discarding.remove(request)
                return
            self._requests[request].put(notice)
            waiter = self._reply_waiters.pop(request, None)
        if waiter is not None:
            loop, ready = waiter
            with contextlib.suppress(RuntimeError):  # the caller's loop may have closed
                loop.call_soon_threadsafe(ready.set)

    def _abandon(self, request) -> None:
        # A caller can time out or stop iterating while the core is still sending.
        # Drop queued data and ignore later replies until the terminal notice.
        with self._lock:
            q = self._requests.pop(request)
            while not q.empty():
                if isinstance(q.get_nowait(), _core.RequestEnded):
                    return
            if not self._closed.is_set():
                self._discarding.add(request)

    def _take(self, q, deadline: float | None):
        while True:
            wait = 0.1 if deadline is None else min(0.1, deadline - time.monotonic())
            if wait <= 0:
                raise TimeoutError("no reply in time")
            if isinstance(q, _core.CallReplies):
                notice = q.recv(wait)
                if notice is not None:
                    return notice
                continue
            if (
                threading.get_ident() == self._delivery_ident
                and q.empty()
                and not self._closed.is_set()
            ):
                self._receive(wait)
                continue
            try:
                return q.get(timeout=wait)
            except queue.Empty:
                if self._closed.is_set():
                    raise RuntimeError("the session is closed") from None

    def notices(self, request, timeout: float | None) -> Iterator:
        """A request's notices, until it ends."""
        deadline = None if timeout is None else time.monotonic() + timeout
        direct = isinstance(request, _core.CallReplies)
        q = request if direct else self._request_queue(request)
        try:
            while True:
                notice = self._take(q, deadline)
                if isinstance(notice, _core.RequestEnded):
                    break
                yield notice
        except (GeneratorExit, TimeoutError, RuntimeError):
            if not direct:
                self._abandon(request)
            raise
        self._end_request(request, notice)

    def _end_request(self, request, notice) -> None:
        if not isinstance(request, _core.CallReplies):
            with self._lock:
                self._requests.pop(request, None)
        if notice.end == "cut_short":
            raise TimeoutError("the call was cut short: no answer in time")

    def replies(self, request, timeout: float | None) -> Iterator[tuple[Any, Any]]:
        """A call's replies as `(value, error)`, until it ends. `TimeoutError` if it's cut
        short."""
        for notice in self.notices(request, timeout):
            yield notice.value, notice.error

    async def areplies(self, request, timeout: float | None) -> AsyncIterator[tuple[Any, Any]]:
        """`replies`, for async code."""
        # A blocking call with async hooks can run its own loop inside a callback.
        if threading.get_ident() == self._delivery_ident:
            for item in self.replies(request, timeout):
                yield item
            return
        loop = asyncio.get_running_loop()
        deadline = None if timeout is None else loop.time() + timeout
        q = self._request_queue(request)
        try:
            while True:
                if deadline is not None and loop.time() >= deadline:
                    raise TimeoutError("no reply in time")
                # Register under the session lock so a reply cannot slip between
                # the empty check and going to sleep.
                with self._lock:
                    if not q.empty():
                        notice = q.get_nowait()
                    else:
                        if self._closed.is_set():
                            raise RuntimeError("the session is closed")
                        notice = None
                        ready = asyncio.Event()
                        self._reply_waiters[request] = loop, ready
                if notice is None:
                    try:
                        async with asyncio.timeout_at(deadline):
                            await ready.wait()
                    except TimeoutError:
                        raise TimeoutError("no reply in time") from None
                    finally:
                        with self._lock:
                            self._reply_waiters.pop(request, None)
                elif isinstance(notice, _core.RequestEnded):
                    break
                else:
                    yield notice.value, notice.error
        except (GeneratorExit, asyncio.CancelledError, TimeoutError, RuntimeError):
            self._abandon(request)
            raise
        self._end_request(request, notice)

    # --- discovery ------------------------------------------------------------------------

    def list_topics(
        self, type_filter: str | type = "", prefix: str = "", timeout: float = 2.0
    ) -> Iterator[dict]:
        """The objects on the network, as metadata dicts: `topic`, `owner` (its session id),
        `type` (its `$id`), `bases`, and `classes` (the type and its bases).

        `type_filter` is a syncable class, a type `$id`, or a class name. `prefix` limits the
        search to topics under it, and may be relative (`./`).
        """
        from SpiriSynq.schema import type_id

        type_arg = None
        name = ""
        if isinstance(type_filter, type):
            type_arg = type_id(type_filter)
        elif ":" in type_filter:
            type_arg = type_filter
        else:
            name = type_filter.lstrip("!")
        request = self.node.discover(self.resolve_topic(prefix) if prefix else None, type_arg)
        with contextlib.suppress(TimeoutError):
            for found in self.notices(request, timeout):
                classes = [found.type_id, *found.bases]
                if name and not any(_names(c, name) for c in classes):
                    continue
                yield {
                    "topic": found.topic,
                    "owner": found.owner,
                    "type": found.type_id,
                    "bases": list(found.bases),
                    "classes": classes,
                }

    def fetch_schema(self, topic: str, timeout: float | None = None) -> dict:
        """The schema the object on `topic` serves. `LookupError` if nobody answers within
        `timeout` seconds (the call timeout by default).

        Asks again until then: an owner that just appeared may not be reachable yet."""
        key = self.resolve_topic(topic)
        deadline = time.monotonic() + (timeout or self.call_timeout)
        while (left := deadline - time.monotonic()) > 0:
            request = self.node.fetch_schema(key)
            with contextlib.suppress(TimeoutError):
                for notice in self.notices(request, left):
                    if notice.error is not None:
                        raise LookupError(f"{topic}: {notice.error[0]}: {notice.error[1]}")
                    return notice.value
            time.sleep(min(0.1, max(0.0, deadline - time.monotonic())))
        raise LookupError(f"nothing serves {topic}")

    def from_topic_untyped(self, topic: str, **options) -> SyncableObject:
        """Mirror the object on `topic` without its class: one made from the schema it serves,
        with every field typed `Any`."""
        from SpiriSynq.syncable_objects import untyped_class

        schema = self.fetch_schema(topic)
        return untyped_class(schema).from_topic(topic, session=self, **options)

    # --- the threads ----------------------------------------------------------------------

    def _receive(self, timeout: float) -> None:
        """Drain a native wakeup or progress a nested wait on the delivery thread."""
        node = self.node
        notice = node.next_notice(timeout)
        while notice is not None:
            changes = []
            while notice is not None and len(changes) < _BATCH:
                if isinstance(notice, _REQUEST_NOTICES):
                    self._post_reply(notice)
                else:
                    changes.append(notice)
                notice = node.next_notice(0)
            if changes:
                self._deliver(changes)

    def _schedule(self, func, *args) -> None:
        if self.loop is None:
            func(*args)
            return
        try:
            self.loop.call_soon_threadsafe(func, *args)
        except RuntimeError:
            logger.debug(f"dropped {getattr(func, '__name__', func)}: loop closed")

    def _deliver(self, notices: list) -> None:
        """Queue notices on their objects' strands, and make sure those strands run."""
        # A single call can skip batching when no earlier change is waiting.
        if self.loop is None and len(notices) == 1 and isinstance(notices[0], _core.Call):
            call = notices[0]
            with self._lock:
                strand = self._strands.get(call.object)
                obj = self._objects.get(call.object)
                idle = strand is None or (not strand and strand.owner is None)
            if idle and obj is not None:
                self._serve(obj, call)
                return
        start = []
        with self._delivered:
            for notice in notices:
                if notice.object not in self._objects:
                    continue
                strand = self._strands.get(notice.object)
                if strand is None:
                    strand = self._strands[notice.object] = _Strand()
                strand.push(notice)
                if strand.owner is None and not strand.scheduled:
                    strand.scheduled = True
                    start.append((notice.object, strand))
            if self._waiting:
                self._delivered.notify_all()
        for object_id, strand in start:
            self._schedule(self._run_strand, object_id, strand)

    def _run_strand(self, object_id: _core.ObjectId, strand: _Strand) -> None:
        """Handle a strand's notices: on a loop, one per callback; otherwise, all of them."""
        me = threading.current_thread()
        with self._lock:
            strand.scheduled = False
            if strand.owner is not None:
                return  # a `wait` is handling them, and reschedules when it's done
            strand.owner = me
        try:
            while (notice := self._next(strand)) is not None:
                self._dispatch(notice)
                if self.loop is not None:
                    break
        finally:
            self._release(object_id, strand)

    def _next(self, strand: _Strand):
        with self._lock:
            return strand.pop()

    def _release(self, object_id: _core.ObjectId, strand: _Strand) -> None:
        with self._lock:
            strand.owner = None
            if not strand or strand.scheduled or self._strands.get(object_id) is not strand:
                return
            strand.scheduled = True
        self._schedule(self._run_strand, object_id, strand)

    def wait(self, obj: SyncableObject, done: threading.Event, timeout: float | None) -> bool:
        """Wait for `done`, set by one of `obj`'s notices.

        Handles `obj`'s notices meanwhile if nothing else is, or if this thread is: called from a
        callback, or on the loop changes are delivered on, waiting can't leave it to the strand.
        """
        me = threading.current_thread()
        with self._lock:
            strand = self._strands.get(obj._synq_id)
            if strand is None:
                strand = self._strands[obj._synq_id] = _Strand()
            nested = strand.owner is me
            elsewhere = (
                threading.get_ident() != self._delivery_ident
                if self.loop is None
                else _running_loop() is not self.loop
            )
            if not nested and (strand.owner is not None or elsewhere):
                strand = None
            elif not nested:
                strand.owner = me
        if strand is None:
            return done.wait(timeout)
        deadline = None if timeout is None else time.monotonic() + timeout
        try:
            while not done.is_set():
                with self._delivered:
                    left = None if deadline is None else deadline - time.monotonic()
                    if (left is not None and left <= 0) or self._closed.is_set():
                        return done.is_set()
                    wait = min(0.1, left) if left is not None else 0.1
                    if not strand and threading.get_ident() != self._delivery_ident:
                        self._waiting += 1
                        try:
                            self._delivered.wait(wait)
                        finally:
                            self._waiting -= 1
                        continue
                    notice = strand.pop()
                if notice is None:
                    self._receive(wait)
                else:
                    self._dispatch(notice)
            return True
        finally:
            if not nested:
                self._release(obj._synq_id, strand)

    def check_on_loop(self, what: str) -> None:
        """Warn, once, when a field of a session with a loop is set off that loop: it changes
        between the loop's steps, not at an `await`."""
        if self.loop is None or self._warned_off_loop or _running_loop() is self.loop:
            return
        self._warned_off_loop = True
        logger.warning(
            f"{what} was set off the session's event loop: set fields on that loop"
            f" (warned once per session)"
        )

    def _dispatch(self, notice) -> None:
        obj = self._object(notice.object)
        if obj is None:
            return
        if isinstance(notice, _core.Call):
            self._serve(obj, notice)
            return
        try:
            obj._synq_notice(notice)
        except Exception:
            logger.exception(f"{obj.synq_absolute_path}: error handling {type(notice).__name__}")

    def _serve(self, obj: SyncableObject, call: _core.Call) -> None:
        if not obj._synq_is_async(call):
            obj._synq_serve(call)
            return
        from SpiriSynq.remote_callables import service_loop

        coroutine = obj._synq_aserve(call)
        try:
            asyncio.run_coroutine_threadsafe(coroutine, self.loop or service_loop())
        except RuntimeError:
            coroutine.close()
            logger.debug(f"{obj.synq_absolute_path}: dropped a call: the loop is closed")

    def close(self) -> None:
        """Close every object and the zenoh session."""
        if self._closed.is_set():
            return
        self._closed.set()
        with self._lock:
            waiters = list(self._reply_waiters.values())
            self._reply_waiters.clear()
        for loop, ready in waiters:
            with contextlib.suppress(RuntimeError):
                loop.call_soon_threadsafe(ready.set)
        with self._delivered:
            self._delivered.notify_all()
        self.node.close()
        _live.discard(self)

    def __del__(self):
        with contextlib.suppress(Exception):
            self.close()


def _names(type_id: str, name: str) -> bool:
    """Whether a type `$id` is of a class called `name`."""
    path = type_id.split(":")[-2] if type_id.startswith("urn:uuid:") else type_id.split(":")[-1]
    return path == name or path.endswith(f".{name}")


def _running_loop() -> asyncio.AbstractEventLoop | None:
    try:
        return asyncio.get_running_loop()
    except RuntimeError:
        return None


_live: weakref.WeakSet[Session] = weakref.WeakSet()


@atexit.register
def _close_all() -> None:
    for session in list(_live):
        with contextlib.suppress(Exception):
            session.close()


class _CurrentSession:
    """The session objects use when they aren't given one: like a `ContextVar`, but the
    default session opens on first use, not on import."""

    def __init__(self):
        import contextvars

        self._var: contextvars.ContextVar[Session | None] = contextvars.ContextVar(
            "current_session", default=None
        )
        self._default: Session | None = None
        self._lock = threading.Lock()

    def get(self) -> Session:
        session = self._var.get()
        if session is not None:
            return session
        with self._lock:
            if self._default is None or self._default._closed.is_set():
                self._default = Session()
            return self._default

    def set(self, session: Session):
        return self._var.set(session)

    def reset(self, token) -> None:
        self._var.reset(token)


current_session = _CurrentSession()
