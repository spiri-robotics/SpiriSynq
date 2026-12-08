"""Where changes are delivered and remote methods run: a session's executor, or its loop."""

import asyncio
import concurrent.futures
import threading
import time
from collections.abc import AsyncIterator
from dataclasses import dataclass

import pytest
from loguru import logger

from SpiriSynq.remote_callables import Query, Reply, RpcException, remote_method, remote_method_raw
from SpiriSynq.session import _Strand
from SpiriSynq.syncable_objects import SyncableObject

from .conftest import wait_for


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


def test_changes_arrive_in_order_on_the_executor(open_session, other):
    executor = concurrent.futures.ThreadPoolExecutor(4, "mine")
    s = open_session("pooled", executor=executor)
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=s)
    heard = []
    gauge.events.value.connect(lambda v: heard.append((v, threading.current_thread().name)))
    mirror = Gauge.from_topic("pooled/gauge", session=other)
    for i in range(1, 21):
        mirror.value = i
    wait_for(lambda: heard and heard[-1][0] == 20)
    values = [v for v, _ in heard]
    assert values == sorted(set(values))  # in order; waiting ones may have been dropped
    assert all(name.startswith("mine") for _, name in heard)
    assert mirror.where().startswith("mine")
    s.close()
    assert executor.submit(lambda: 1).result() == 1  # not the session's to shut down
    executor.shutdown()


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
    assert mirror.where() != "loop"  # plain `def` methods run on the executor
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
    executor = concurrent.futures.ThreadPoolExecutor(1)
    s = open_session("closing", executor=executor)
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=s)
    executor.shutdown()
    s._schedule(print, "never")
    s._schedule_call(gauge, None)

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


def test_async_handlers_on_an_executor_run_to_the_end(open_session, other):
    gauge = Gauge("gauge", synq_authoritive=True, synq_session=other)
    s = open_session("pooled")
    mirror = Gauge.from_topic("other/gauge", session=s)
    seen = []

    async def on_value(value):
        seen.append(("start", value))
        await asyncio.sleep(0.01)
        seen.append(("end", value))

    mirror.events.value.connect(on_value)
    gauge.value = 1
    wait_for(lambda: seen)  # else 2 may replace 1 before 1's handler starts
    gauge.value = 2
    wait_for(lambda: len(seen) == 4)
    assert seen == [("start", 1), ("end", 1), ("start", 2), ("end", 2)]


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
