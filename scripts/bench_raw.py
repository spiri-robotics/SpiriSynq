"""Compare release builds with `uv run --no-sync python scripts/bench_raw.py`.

Two sessions in one process, TCP loopback with multicast off. Payloads are already
in RAM. Each reported number is the median of five warmed batches. Writes wait
for each acknowledgement. Reads consume replies as they arrive.
"""

import random
from collections.abc import AsyncIterator, Iterator
from contextlib import closing
from dataclasses import dataclass
from statistics import median
from time import perf_counter

from SpiriSynq.remote_callables import Call, Query, Reply, remote_method, remote_method_raw
from SpiriSynq.session import Session
from SpiriSynq.syncable_objects import SyncableObject

MIB = 1 << 20
_rng = random.Random(173)
CHUNKS = tuple(_rng.randbytes(MIB) for _ in range(64))


@dataclass
class Peer(SyncableObject):
    synq_type_id = "392d6d35-4321-440c-9c76-5be4b491c7b9:1"

    @remote_method
    def ping(self) -> int:
        return 1

    @remote_method
    def add(self, x: int, y: int) -> int:
        return x + y

    @remote_method
    def numbers(self, n: int) -> Iterator[int]:
        yield from range(n)

    @remote_method_raw
    def write(self, query: Query) -> Reply:
        return Reply.encode(len(query.payload))

    @write.before_call
    def write(self, call: Call, data: bytes) -> None:
        call.send_sync(data, encoding="zenoh/bytes", attachment=b"offset")

    @remote_method_raw
    async def hooked(self, query: Query) -> AsyncIterator[Reply]:
        yield Reply.encode(len(query.payload))

    @hooked.before_call
    async def hooked(self, call: Call, data: bytes) -> None:
        await call.send(data, encoding="zenoh/bytes", attachment=b"offset")

    @hooked.after_call
    async def hooked(self, replies) -> AsyncIterator[int]:
        async for reply in replies:
            yield reply.decode()

    @remote_method_raw(generator=True)
    async def read(self, query: Query) -> AsyncIterator[Reply]:
        for chunk in CHUNKS:
            yield Reply(chunk)


def measure(name, operation, count, mib=0):
    operation()
    samples = []
    for _ in range(5):
        start = perf_counter()
        for _ in range(count):
            operation()
        elapsed = perf_counter() - start
        samples.append(count * mib / elapsed if mib else elapsed * 1e6 / count)
    unit = "MiB/s" if mib else "us/call"
    print(f"{name}: {median(samples):.1f} {unit}", flush=True)


def run(peer):
    def ping():
        result = peer.ping()
        assert result == 1

    def small():
        size = peer.write(b"x")
        assert size == 1

    def upload():
        for chunk in CHUNKS:
            size = peer.write(chunk)
            assert size == MIB

    def upload_hooked():
        for chunk in CHUNKS:
            size = peer.hooked(chunk)
            assert size == MIB

    def download():
        size = sum(map(len, peer.read()))
        assert size == len(CHUNKS) * MIB

    # Verify contents outside the timed batches.
    for received, expected in zip(peer.read(), CHUNKS, strict=True):
        assert received == expected
    measure("ordinary RPC", ping, 200)
    measure("one-byte raw RPC", small, 150)
    measure("raw writes", upload, 2, len(CHUNKS))
    measure("raw writes with reply hook", upload_hooked, 2, len(CHUNKS))
    measure("streamed reads", download, 2, len(CHUNKS))


def main():
    config = {
        "listen": {"endpoints": ["tcp/127.0.0.1:0"]},
        "scouting": {"multicast": {"enabled": False}},
    }
    with closing(Session(config, base_topic="host")) as server:
        client = config | {"connect": {"endpoints": [server.node.locators()[0]]}}
        with closing(Session(client, base_topic="client")) as caller:
            owner = Peer("bench", synq_authoritive=True, synq_session=server)
            run(Peer.from_topic(owner.synq_absolute_path, session=caller))


if __name__ == "__main__":
    main()
