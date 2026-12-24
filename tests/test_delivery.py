"""Where changes are delivered and remote methods run: a session's delivery thread, or its loop."""

import asyncio
import threading
import time
from collections.abc import AsyncIterator, Iterator
from contextlib import closing
from dataclasses import dataclass

import pytest
from loguru import logger

from SpiriSynq.remote_callables import Query, Reply, RpcException, remote_method, remote_method_raw
from SpiriSynq.session import Session, _Strand
from SpiriSynq.syncable_objects import SyncableObject

from .conftest import config, wait_for


@dataclass
class Gauge(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000060:1"
    value: int = 0

    @remote_method
    def read(self) -> int:
        return self.value

    @remote_method
    def where(self) -> str:
        return threading.current_thread().name

    @remote_method
    async def awhere(self) -> str:
        await asyncio.sleep(0)
        return threading.current_thread().name

    @remote_method
    async def count(self, n: int) -> AsyncIterator[int]:
        for i in range(n):
            await asyncio.sleep(0)
            yield i

    @remote_method
    async def fail(self) -> None:
        raise PermissionError("not you")

    @remote_method_raw
    async def raw(self, query: Query) -> AsyncIterator[Reply]:
        yield Reply.encode(threading.current_thread().name)

    @remote_method_raw
    async def not_replies(self, query: Query) -> AsyncIterator[Reply]:
        yield "nope"

    @remote_method
    def hooked(self) -> int:
        return 1

    @hooked.after_call
    async def hooked(self, replies) -> AsyncIterator[str]:
        async for reply in replies:
            yield f"{reply.decode()} on {threading.current_thread().name}"


@pytest.fixture
def loop():
    """An event loop running on a thread of its own, named `loop`."""
    loop = asyncio.new_event_loop()
    thread = threading.Thread(target=loop.run_forever, name="loop", daemon=True)
    thread.start()
    yield loop
    loop.call_soon_threadsafe(loop.stop)
    thread.join()
    loop.close()


def on_loop(loop, func):
    """Run `func()` as a coroutine step on `loop`, and return what it returns."""

    async def step():
        return func()

    return asyncio.run_coroutine_threadsafe(step(), loop).result(10)


def test_changes_arrive_in_order_on_native_threads(open_session, other):
    s = open_session("pooled")
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=s)
    heard = []
    gauge.events.value.connect(lambda v: heard.append((v, threading.current_thread().name)))
    mirror = Gauge.from_topic("pooled/gauge", session=other)
    for i in range(1, 21):
        mirror.value = i
    wait_for(lambda: heard and heard[-1][0] == 20)
    values = [v for v, _ in heard]
    assert values == sorted(set(values))  # in order; waiting ones may have been dropped
    assert not hasattr(s, "_pump")
    assert all(name != threading.current_thread().name for _, name in heard)
    # A fresh Python thread state on each native callback would lose its
    # thread-local data, including the identity returned by current_thread().
    assert mirror.where() == mirror.where() == heard[-1][1]
    assert mirror.awhere() == "SpiriSynq async"


def test_callback_can_wait_for_another_call(session, other):
    first = Gauge("first", synq_authoritive=True)
    second = Gauge("second", synq_authoritive=True, synq_session=other)
    proxy = Gauge.from_topic("other/second", session=session)
    mirror = Gauge.from_topic("host/first", session=other)
    seen = []
    first.events.value.connect(
        lambda v: seen.append((threading.current_thread(), proxy.read(), proxy.hooked()))
    )
    mirror.value = 7
    wait_for(lambda: seen)
    thread, value, hooked = seen[0]
    assert thread is not threading.current_thread()
    assert (value, hooked) == (second.value, f"1 on {thread.name}")


def test_changes_and_async_methods_on_a_loop(open_session, other, loop):
    s = open_session("looped", loop=loop)
    gauge = on_loop(loop, lambda: Gauge("gauge", synq_authoritive=True, synq_session=s))
    heard = []
    gauge.events.value.connect(lambda v: heard.append((v, threading.current_thread().name)))
    mirror = Gauge.from_topic("looped/gauge", session=other)
    mirror.value = 5
    wait_for(lambda: heard == [(5, "loop")])
    assert mirror.awhere() == "loop"
    assert list(mirror.count(3)) == [0, 1, 2]
    assert mirror.raw() == "loop"
    assert mirror.where() == "loop"
    with pytest.raises(RpcException, match="PermissionError: not you"):
        mirror.fail()
    with pytest.raises(RpcException, match="TypeError"):
        mirror.not_replies()


def test_a_mirror_on_a_loop(open_session, other, loop):
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=other)
    s = open_session("looped", loop=loop)
    # Made on the loop, waiting there for its state: the loop's thread handles its notices.
    mirror = on_loop(loop, lambda: Gauge.from_topic("other/gauge", session=s))
    heard = []
    mirror.events.value.connect(lambda v: heard.append(threading.current_thread().name))
    gauge.value = 2
    wait_for(lambda: heard == ["loop"])
    # Made off the loop: it waits for the loop to handle them.
    other_mirror = Gauge.from_topic("other/gauge", session=s)
    assert other_mirror.value == 2
    on_loop(loop, lambda: mirror.synq_rehydrate())


def test_waiting_while_another_thread_handles_the_notices(session):
    gauge = Gauge("gauge", synq_authoritive=True)
    strand = session._strands.setdefault(gauge._synq_id, _Strand())
    strand.owner = threading.Thread()
    done = threading.Event()
    done.set()
    assert session.wait(gauge, done, 1.0)
    strand.owner = None


def test_strands_that_are_gone_or_taken(session):
    gauge = Gauge("gauge", synq_authoritive=True)
    strand = _Strand()
    strand.owner = threading.Thread()
    session._run_strand(gauge._synq_id, strand)  # someone else is handling them: nothing to do
    assert strand.owner is not None
    strand.owner = None
    strand.push(object())
    session._release(gauge._synq_id, strand)  # not the object's strand (any more): left alone
    assert not strand.scheduled

    class Notice:
        object = "nobody"

    session._deliver([Notice()])  # for no object: dropped
    session._dispatch(Notice())  # its object gone by its turn: dropped
    assert "nobody" not in session._strands


def test_nowhere_to_deliver(open_session):
    loop = asyncio.new_event_loop()
    loop.close()
    looped = open_session("closed", loop=loop)
    on_closed = Gauge("gauge", synq_authoritive=True, synq_session=looped)
    looped._schedule(print, "never")

    class Call:
        object = on_closed._synq_id
        method = "awhere"

    looped._serve(on_closed, Call())  # the loop is closed: dropped


def test_a_session_without_its_strand_registers_one(session):
    gauge = Gauge("gauge", synq_authoritive=True)
    session._strands.pop(gauge._synq_id, None)
    done = threading.Event()
    done.set()
    assert session.wait(gauge, done, 0.1)
    assert isinstance(session._strands[gauge._synq_id], _Strand)


def test_notices_left_behind_are_rescheduled(session):
    gauge = Gauge("gauge", synq_authoritive=True)

    class Notice:
        object = gauge._synq_id

    strand = session._strands.setdefault(gauge._synq_id, _Strand())
    strand.owner = threading.current_thread()
    strand.push(Notice())
    strand.push(Notice())
    session._release(gauge._synq_id, strand)  # as a `wait` that stopped early would
    wait_for(lambda: not strand and not strand.scheduled and strand.owner is None)


def test_waiting_for_the_network_without_blocking_the_loop(open_session, other, loop):
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=other)
    gauge.value = 4
    s = open_session("looped", loop=loop)

    async def main():
        mirror = await Gauge.from_topic.as_async("other/gauge", session=s)
        assert mirror.value == 4
        await mirror.synq_rehydrate.as_async()
        later = await Gauge.from_topic.as_async("other/gauge", session=s, wait=False)
        with pytest.raises(TimeoutError, match="nobody served other/none"):
            await Gauge.from_topic.as_async("other/none", session=s, timeout=0.2)
        gauge.close()
        with pytest.raises(TimeoutError, match="nobody served other/gauge"):
            await mirror.synq_rehydrate.as_async(timeout=0.2)
        return later

    assert asyncio.run_coroutine_threadsafe(main(), loop).result(10) is not None
    assert Gauge.synq_rehydrate.__name__ == "synq_rehydrate"  # on the class: the method itself
    assert Gauge.from_topic.__name__ == "from_topic"


def test_hooks_run_on_the_calling_thread(other):
    gauge = Gauge("gauge", synq_authoritive=True)
    mirror = Gauge.from_topic("host/gauge", session=other)
    assert mirror.hooked() == f"1 on {threading.current_thread().name}"

    async def main():
        # A blocking call on a running loop: its hooks can't run on this thread.
        return mirror.hooked()

    assert asyncio.run(main()) == "1 on SpiriSynq hooks"
    gauge.close()


def test_an_owner_runs_its_async_method_from_a_running_loop(session):
    gauge = Gauge("gauge", synq_authoritive=True)
    assert gauge.awhere() == threading.current_thread().name

    async def main():
        return gauge.awhere()

    assert asyncio.run(main()) == "SpiriSynq hooks"


def test_setting_a_field_off_the_loop_warns_once(open_session, loop):
    s = open_session("looped", loop=loop)
    gauge = on_loop(loop, lambda: Gauge("gauge", synq_authoritive=True, synq_session=s))
    warnings = []
    handler = logger.add(warnings.append, level="WARNING", format="{message}")
    try:
        on_loop(loop, lambda: setattr(gauge, "value", 1))  # on the loop: fine
        gauge.value = 2
        gauge.value = 3
    finally:
        logger.remove(handler)
    assert len(warnings) == 1
    assert "looped/gauge: value was set off the session's event loop" in warnings[0]


def test_a_call_runs_after_the_changes_before_it(other):
    gauge = Gauge("gauge", synq_authoritive=True)
    slow = []
    gauge.events.value.connect(lambda v: slow.append(time.sleep(0.002)))  # holds the strand up
    mirror = Gauge.from_topic("host/gauge", session=other)
    for i in range(1, 31):
        mirror.value = i
        assert mirror.read() == i
    gauge.close()


def test_async_handlers_on_a_loop_run_as_tasks(open_session, other, loop):
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=other)
    s = open_session("looped", loop=loop)
    mirror = Gauge.from_topic("other/gauge", session=s)
    seen = []

    async def on_value(value):
        seen.append(("start", value, threading.current_thread().name))
        await asyncio.sleep(0.05)
        seen.append(("end", value))

    mirror.events.value.connect(on_value)
    gauge.value = 1
    wait_for(lambda: len(seen) >= 1)
    gauge.value = 2
    wait_for(lambda: len(seen) == 4)
    # The second started while the first was still awaiting: tasks run beside later changes.
    assert seen[:2] == [("start", 1, "loop"), ("start", 2, "loop")]


def test_async_signal_does_not_block_default_delivery(other):
    gauge = Gauge("gauge", synq_authoritive=True)
    mirror = Gauge.from_topic("host/gauge", session=other)
    started = threading.Event()
    finished = threading.Event()
    gate = asyncio.Event()

    async def on_value(value):
        if value == 1:
            started.set()
            await gate.wait()
            finished.set()
        else:
            gate.set()

    mirror.events.value.connect(on_value)
    gauge.value = 1
    wait_for(started.is_set)
    gauge.value = 2
    wait_for(finished.is_set)


def test_a_failing_async_handler_is_logged(open_session, other, loop):
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=other)
    s = open_session("looped", loop=loop)
    mirror = Gauge.from_topic("other/gauge", session=s)
    errors = []
    handler = logger.add(errors.append, level="ERROR", format="{message}")

    async def broken(value):
        raise RuntimeError("handler broke")

    try:
        mirror.events.value.connect(broken)
        gauge.value = 1
        wait_for(lambda: errors)
    finally:
        logger.remove(handler)
    assert "an async signal handler failed" in errors[0]


def test_field_callbacks_cant_be_async():
    from SpiriSynq.callbacks import on_change

    with pytest.raises(TypeError, match="can't be async def"):

        class Wrong(SyncableObject):
            value: int = 0

            @on_change.mirror("value")
            async def on_value(self, value): ...


def test_the_async_handler_runner(monkeypatch):
    from psygnal import _async as psygnal_async

    from SpiriSynq.callbacks import AsyncHandlers, install_async_handlers

    mine = object()
    monkeypatch.setattr(psygnal_async, "_ASYNC_BACKEND", mine)
    install_async_handlers()  # the program's own is kept
    assert psygnal_async.get_async_backend() is mine
    handlers = AsyncHandlers()
    asyncio.run(handlers.run())  # nothing to run

    class Gone:
        def dereference(self):
            return None

    handlers.put((Gone(), ()))  # a handler that's been collected: nothing to start
    handlers.close()  # psygnal 0.17 asks a backend to close; 0.15.1 never calls it
    assert not handlers.running.is_set(), "closing leaves the running flag up"


def test_a_waiting_change_is_dropped_for_a_newer_one(monkeypatch):
    from SpiriSynq import session as session_module

    # Stand-ins for the core's notices: a dict with a "field" is a droppable change.
    monkeypatch.setattr(session_module, "_droppable", lambda n: n.get("field"))
    monkeypatch.setattr(session_module, "_barrier", lambda n: "call" in n)
    a1, b1, sample, a2, call, a3 = (
        {"field": "a", "v": 1},
        {"field": "b", "v": 1},
        {"sample": True},
        {"field": "a", "v": 2},
        {"call": True},
        {"field": "a", "v": 3},
    )
    strand = _Strand()
    for n in (a1, b1, sample, a2, call, a3):
        strand.push(n)
    # a1 gave way to a2, across a sample; a2 isn't replaced by a3, which came after the call.
    assert [strand.pop() for _ in range(5)] == [b1, sample, a2, call, a3]
    assert strand.pop() is None and not strand and not strand.latest
    strand.push(a1)
    assert strand.pop() is a1
    strand.push(a2)  # a1 was handled: nothing to drop
    assert strand.pop() is a2


@dataclass
class Feed(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000061:1"
    value: int = 0
    chunk: str = ""

    def chunk_before_send(self, chunk: str, sample) -> None:
        sample.send(chunk.encode(), encoding="text/plain")

    def chunk_after_receive(self, sample) -> str:
        return sample.payload.decode()


def test_a_slow_handler_skips_to_the_latest_value(other):
    feed = Feed("feed", synq_authoritive=True)
    mirror = Feed.from_topic("host/feed", session=other)
    values, chunks = [], []

    def slow(value):
        time.sleep(0.005)
        values.append(value)

    mirror.events.value.connect(slow)
    mirror.events.chunk.connect(lambda c: (time.sleep(0.005), chunks.append(c)))
    for i in range(1, 101):
        feed.value = i
        feed.chunk = str(i)
    wait_for(lambda: values and values[-1] == 100 and len(chunks) == 100, timeout=10)
    assert values == sorted(values) and len(values) < 100  # in order, some dropped
    assert chunks == [str(i) for i in range(1, 101)]  # its own encoding: every sample kept
    feed.close()


def test_slow_steps_fail_and_delivery_continues(open_session, other):
    @dataclass
    class Slow(Gauge):
        synq_type_id = "c0fae594-09f3-4ac9-9f68-63e1fdc5abef:1"

        @remote_method
        def pause(self) -> int:
            threading.Event().wait(0.06)
            return 1

        @remote_method_raw(generator=True)
        def pieces(self, query: Query) -> Iterator[Reply]:
            yield Reply(b"first")
            threading.Event().wait(0.06)
            yield Reply(b"late")

    s = open_session("timed", handler_timeout=0.025, handler_cutoff=2)
    owner = Slow("gauge", synq_authoritive=True, synq_session=s)
    mirror = Slow.from_topic("timed/gauge", session=other)
    with pytest.raises(RpcException, match="TimeoutError.*pause"):
        mirror.pause()
    replies = mirror.pieces()
    assert next(replies) == b"first"
    with pytest.raises(RpcException, match="TimeoutError.*pieces"):
        next(replies)
    errors = []
    handler = logger.add(errors.append, level="ERROR")
    try:
        owner.events.value.connect(lambda v: threading.Event().wait(0.06))
        mirror.value = 7
        wait_for(lambda: any("blocked synchronous delivery" in m for m in errors))
        assert mirror.read() == 7
    finally:
        logger.remove(handler)


def test_abort_policy_is_process_wide():
    import signal
    import subprocess
    import sys

    code = """
import sys, threading
from dataclasses import dataclass
from SpiriSynq.session import Session
from SpiriSynq.syncable_objects import SyncableObject
from SpiriSynq.remote_callables import remote_method
if sys.platform != 'win32':
    import resource
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))

@dataclass
class Blocked(SyncableObject):
    synq_type_id = "aa1305b8-6079-4087-aae0-88309e473c41:1"

    @remote_method
    def hang(self) -> int:
        threading.Event().wait()
        return 0

s = Session({"listen": {"endpoints": ["tcp/127.0.0.1:0"]},
             "scouting": {"multicast": {"enabled": False}}},
             base_topic="local", handler_policy="abort")
owner = Blocked("blocked", synq_authoritive=True, synq_session=s)
mirror = Blocked.from_topic("local/blocked", session=s)
mirror.hang()
"""
    result = subprocess.run([sys.executable, "-c", code], capture_output=True, timeout=10)
    if sys.platform != "win32":
        assert result.returncode == -signal.SIGABRT, result.stderr
    assert b"hang blocked synchronous delivery for 200ms" in result.stderr


def test_default_policy_interrupts_synchronous_code_and_keeps_serving(other):
    caught = threading.Event()
    completed = threading.Event()

    @dataclass
    class Busy(Gauge):
        synq_type_id = "f8480ba8-1e96-43de-92f4-d7efe1e8fef7:1"

        @remote_method
        def unhandled(self) -> int:
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline:
                pass
            completed.set()
            return 42

        @remote_method
        def spin(self) -> int:
            def work():
                deadline = time.monotonic() + 2.0
                while time.monotonic() < deadline:
                    pass

            try:
                work()
            except TimeoutError:
                caught.set()
                raise
            return 42

    owner = Busy("busy", synq_authoritive=True)
    mirror = Busy.from_topic("host/busy", session=other)
    with pytest.raises(RpcException, match="TimeoutError.*spin"):
        mirror.spin()
    assert caught.is_set()
    with pytest.raises(RpcException, match="TimeoutError.*unhandled"):
        mirror.unhandled()
    assert not completed.is_set()
    assert mirror.read() == owner.value


def test_nested_rpc_on_the_same_connection():
    @dataclass
    class Peer(Gauge):
        synq_type_id = "1a2b3c4d-0000-4000-8000-000000000061:1"

        @remote_method
        def nested(self) -> int:
            return proxy.read()

        @remote_method
        def keyword(self, *, value: int = 7) -> int:
            return value

    with (
        closing(Session(config(), base_topic="a")) as a,
        closing(Session(config(a.node.locators()[0]), base_topic="b")) as b,
    ):
        owner = Peer("test", synq_authoritive=True, synq_session=a)
        target = Peer("test", synq_authoritive=True, synq_session=b, value=42)
        proxy = Peer.from_topic(target.synq_absolute_path, session=a)
        caller = Peer.from_topic(owner.synq_absolute_path, session=b)
        assert caller.nested() == 42
        assert caller.keyword() == 7
        assert caller.keyword(value=3) == 3
        with pytest.raises(TypeError):
            caller.keyword(3)
