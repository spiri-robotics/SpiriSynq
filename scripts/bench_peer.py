"""One warmed RPC measurement. Run the owner and caller in separate interpreters."""

import json
import os
import random
import socket
import subprocess
import sys
from collections.abc import AsyncIterator, Iterator
from contextlib import closing
from dataclasses import dataclass
from functools import wraps
from importlib.metadata import version
from itertools import cycle
from time import perf_counter_ns
from unittest.mock import patch

from loguru import logger

logger.remove()
GAP_US = int(os.getenv("SYNQ_BENCH_GAP_US", "0"))
MIB = 1 << 20
_rng = random.Random(173)
CHUNKS = tuple(_rng.randbytes(MIB) for _ in range(64))
LEGACY = version("SpiriSynq").startswith("0.")


def connect(endpoint, owner):
    config = {
        "listen": {"endpoints": [endpoint if owner else "tcp/127.0.0.1:0"]},
        "scouting": {"multicast": {"enabled": False}},
    }
    if not owner:
        config["connect"] = {"endpoints": [endpoint]}
    topic = "host" if owner else "client"
    if LEGACY:
        import zenoh

        # 0.x opens its default session at import. Keep that session TCP-only too.
        os.environ["SPIRI_SYNQ_BASE_TOPIC"] = topic
        open_session = zenoh.open
        with patch.object(
            zenoh, "open", lambda _: open_session(zenoh.Config.from_json5(json.dumps(config)))
        ):
            from SpiriSynq.session import current_session

        return current_session.get()

    from SpiriSynq.session import Session

    return Session(config, base_topic=topic)


def peer_type(sent=None):
    def instrument(func):
        if sent is None:
            return func

        @wraps(func)
        def traced(self, n):
            times = [perf_counter_ns()]
            for value in func(self, n):
                yield value
                # The generator resumes after the preceding reply was submitted.
                times.append(perf_counter_ns())
            sent.append(times)

        return traced

    from SpiriSynq.remote_callables import remote_method
    from SpiriSynq.syncable_objects import SyncableObject

    if LEGACY:
        import zenoh
    else:
        from SpiriSynq.remote_callables import Call, Query, Reply, remote_method_raw

    method = remote_method() if LEGACY else remote_method

    @dataclass
    class TypedPeer(SyncableObject):
        synq_type_id = "392d6d35-4321-440c-9c76-5be4b491c7b9:1"

        @method
        def ping(self) -> int:
            return 1

        @method
        def add(self, x: int, y: int) -> int:
            return x + y

        @method
        @instrument
        def numbers(self, n: int) -> Iterator[int]:
            yield from range(n)

        if GAP_US:

            @method
            def paced(self, n: int) -> Iterator[int]:
                for i in range(n):
                    if i:
                        until = perf_counter_ns() + GAP_US * 1000
                        while perf_counter_ns() < until:
                            pass
                    yield i

        if LEGACY:

            @method
            def write(self) -> int:
                raise AssertionError

            @write.server()
            def write(self, query):
                data = bytes(query.payload)
                if bytes(query.attachment) != b"offset":
                    raise ValueError("missing offset")
                query.reply(
                    query.key_expr,
                    self.synq_session.type_registry.dumps(len(data)),
                    encoding=zenoh.Encoding.APPLICATION_YAML,
                )

            @method
            def read(self):
                raise AssertionError

            @read.server()
            def read(self, query):
                for chunk in CHUNKS:
                    query.reply(query.key_expr, chunk, encoding=zenoh.Encoding.ZENOH_BYTES)

        elif hasattr(Call, "send_sync"):

            @remote_method_raw
            def write(self, query: Query) -> Reply:
                if query.attachment != b"offset":
                    raise ValueError("missing offset")
                return Reply.encode(len(query.payload))

            @write.before_call
            def write(self, call: Call, data: bytes) -> None:
                call.send_sync(data, encoding="zenoh/bytes", attachment=b"offset")

            @remote_method_raw(generator=True)
            async def read(self, query: Query) -> AsyncIterator[Reply]:
                for chunk in CHUNKS:
                    yield Reply(chunk)

    return TypedPeer


def raw_operations(peer):
    if not LEGACY:
        return lambda data: peer.write(data), lambda: peer.read()

    # The 0.x harness used the session directly and consumed the complete response.
    import zenoh

    caller = peer.synq_session
    get = caller.zenoh_session.get
    path = peer.synq_absolute_path
    none = zenoh.QueryConsolidation(zenoh.ConsolidationMode.NONE)

    def write(data):
        (reply,) = get(
            path + "/write",
            payload=data,
            attachment=b"offset",
            encoding=zenoh.Encoding.ZENOH_BYTES,
            consolidation=none,
        )
        return caller.type_registry.load(reply.ok.payload.to_string())

    def read():
        for reply in get(path + "/read", consolidation=none):
            yield bytes(reply.ok.payload)

    return write, read


def measure(peer, count):
    samples = {}

    def record(name, operation, expected, n):
        values = []
        for i in range(n + min(20, n)):
            start = perf_counter_ns()
            result = operation()
            elapsed = perf_counter_ns() - start
            if result != expected:
                raise ValueError(f"{name} returned an incorrect result")
            del result
            if i >= min(20, n):
                values.append(elapsed / 1000)
        samples[name] = values

    record("ping", lambda: peer.ping(), 1, count)
    record("add", lambda: peer.add(17, 25), 42, count)
    record("64 integers", lambda: list(peer.numbers(64)), list(range(64)), max(1, count // 5))
    first = []
    for i in range(max(1, count // 5) + 5):
        start = perf_counter_ns()
        stream = iter(peer.numbers(64))
        value = next(stream)
        elapsed = perf_counter_ns() - start
        if [value, *stream] != list(range(64)):
            raise ValueError("invalid stream")
        if i >= 5:
            first.append(elapsed / 1000)
    samples["first of 64"] = first

    if hasattr(peer, "write"):
        write, read = raw_operations(peer)
        record("1 B write", lambda: write(b"x"), 1, count)
        chunks = cycle(CHUNKS)
        record("1 MiB write", lambda: write(next(chunks)), MIB, max(1, count // 2))
        if tuple(read()) != CHUNKS:
            raise ValueError("invalid read")
        record("64 MiB read", lambda: sum(map(len, read())), len(CHUNKS) * MIB, max(1, count // 25))
    if GAP_US:
        record(
            f"64 integers ({GAP_US} µs Python pause)",
            lambda: list(peer.paced(64)),
            list(range(64)),
            max(1, count // 5),
        )
    return samples


def trace_stream(peer, count):
    calls = []
    for _ in range(count + 20):
        times = [perf_counter_ns()]
        values = []
        for value in peer.numbers(64):
            times.append(perf_counter_ns())
            values.append(value)
        times.append(perf_counter_ns())
        if values != list(range(64)):
            raise ValueError("invalid traced stream")
        calls.append(times)
    return calls


if __name__ == "__main__":
    trace = os.environ.get("SYNQ_BENCH_TRACE") == "1"
    count = int(sys.argv[1])
    if len(sys.argv) == 2:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            endpoint = f"tcp/127.0.0.1:{sock.getsockname()[1]}"
        with closing(connect(endpoint, True)) as session:
            sent = [] if trace else None
            owner = peer_type(sent)("bench", synq_authoritive=True, synq_session=session)
            result = subprocess.run(
                [sys.executable, __file__, str(count), endpoint, owner.synq_absolute_path],
                check=True,
                timeout=120,
                stdout=subprocess.PIPE if trace else None,
            )
            if trace:
                received = json.loads(result.stdout)
                print(json.dumps(list(zip(sent, received, strict=True))[20:]))
    else:
        with closing(connect(sys.argv[2], False)) as session:
            peer = peer_type().from_topic(sys.argv[3], session=session)
            print(json.dumps(trace_stream(peer, count) if trace else measure(peer, count)))
