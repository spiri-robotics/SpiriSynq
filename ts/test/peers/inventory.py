"""Types whose generated modules the TypeScript tests import.

`ts/test/generated.test.ts` mirrors and owns objects of these types through the modules `synq
schema generate --lang ts` writes, so a generated module has to work at run time and not only
type-check. To regenerate the fixture:

    PYTHONPATH=ts/test/peers uv run --no-sync synq schema export inventory --out /tmp/gen-in
    uv run --no-sync synq schema generate --lang ts \
        --out ts/test/fixtures/generated /tmp/gen-in/*.json

`Depot.mode` is a `Literal`, which no language other than Python narrows: the TypeScript reader
takes it as a field of anything. `stock_of` names its key from a parameter, and `count_down` is a
generator, so the module carries `x-key` and `x-generator`.
"""

from dataclasses import dataclass
from typing import Literal

from SpiriSynq.remote_callables import remote_method
from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Crate(SyncableObject):
    """What a depot keeps on a shelf."""

    synq_type_id = "5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b3:1"

    label: str = ""
    weight: float = 0.0


@dataclass
class Depot(SyncableObject):
    """A place that keeps crates, and answers for them."""

    synq_type_id = "5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b4:1"

    name: str = ""
    mode: Literal["drive", "park"] = "park"
    free: int = 0
    shelf: Crate | None = None

    @remote_method
    def reserve(self, count: int = 1) -> int:
        """Give back how many places are left."""
        return self.free - count

    @remote_method(key="stock/{sku}")
    def stock_of(self, sku: str) -> int:
        """How many of one item are in."""
        return len(sku)

    @remote_method
    def count_down(self, start: int = 3) -> list[int]:
        yield from range(start)


@dataclass
class Rack(Depot):
    """A Depot that stands in rows: a subclass of the type it extends."""

    synq_type_id = "5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b5:1"

    rows: int = 0
