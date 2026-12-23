"""Every field setting a syncable field can carry, declared the way Python declares them.

This module exists to be exported, not run. `ts/test/types.test.ts` builds the same type in
TypeScript and compares the two schemas, so the fixture is real Python output rather than
something typed by hand. To regenerate it:

    PYTHONPATH=ts/test/peers uv run --no-sync synq schema export flags --out ts/test/fixtures

`Flags.place` puts a struct in `$defs`, and `stream` is on demand, so its key carries the `@`.
"""

from dataclasses import dataclass

from SpiriSynq import qos
from SpiriSynq.syncable_objects import SubSyncableDataclass, SyncableObject


@dataclass
class Gps(SubSyncableDataclass):
    # No docstring on purpose: a description would land in the schema, and the TypeScript
    # declaration this fixture is compared against has no way to carry one.

    latitude: float = 0.0
    longitude: float = 0.0


@dataclass
class Flags(SyncableObject):
    # One field for each setting in the schema's property vocabulary. No docstring, as for Gps.

    synq_type_id = "7c4b9d1e-2f6a-4c38-9b5a-8e0d1f2a3b4c:1"

    plain: float = 0.0
    numbers: list[int] | None = None
    place: Gps | None = None
    raw: bytes = b""
    tags: set[str] | None = None
    counts: dict[str, int] | None = None
    optional_str: str | None = None

    slow: float = 0.0
    slow_qos = qos.background

    sure: int = 0
    sure_reliability = qos.reliable

    mine: int = 0
    mine_ignore_incoming = True

    # On demand, ignores incoming writes, and published only while someone listens: a stream.
    stream: bytes = b""
    stream_on_demand = True
    stream_ignore_incoming = True
    stream_lazy = True

    # Held like any other field, but left out of what a new mirror fetches.
    big_state: int = 0

    synq_skip_rehydrate = {"big_state"}
