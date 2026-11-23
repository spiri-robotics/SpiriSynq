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
    wait_for(lambda: len(heard) == 20)
    assert [v for v, _ in heard] == list(range(1, 21))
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
    strand.notices.append(object())
    session._release(gauge._synq_id, strand)  # not the object's strand (any more): left alone
    assert not strand.scheduled

    class Notice:
        object = "nobody"

    session._deliver([Notice()])  # for no object: dropped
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
    strand.notices.extend([Notice(), Notice()])
    session._release(gauge._synq_id, strand)  # as a `wait` that stopped early would
    wait_for(lambda: not strand.notices and not strand.scheduled and strand.owner is None)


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
