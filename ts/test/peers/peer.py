"""A Python peer for the TypeScript package's tests, driven by JSON lines on stdin.

It owns and mirrors objects of the types below, or of types given by their schemas, and prints
what happens: `ready`, then a line per answer or event, each `<word> <JSON>`.
"""

import base64
import json
import sys
import threading
from collections.abc import Iterator
from dataclasses import dataclass, field, fields

from SpiriSynq.remote_callables import remote_method
from SpiriSynq.schema import class_from_schema, get_schema
from SpiriSynq.session import Session
from SpiriSynq.syncable_objects import SubSyncableDataclass, SyncableObject


@dataclass
class Gps(SubSyncableDataclass):
    latitude: float = 0.0
    longitude: float = 0.0


@dataclass
class Battery(SyncableObject):
    synq_type_id = "3f1c9a2e-5b7d-4e8f-a1c3-6d9b2e4f7a10:1"
    voltage: float = 12.5
    cells: list[float] = field(default_factory=list)
    label: str = ""
    raw: bytes = b""
    tags: set[str] = field(default_factory=set)
    counts: dict[str, int] = field(default_factory=dict)
    gps: Gps = field(default_factory=Gps)

    @remote_method
    def set_limit(self, percent: int) -> int:
        self.label = f"limit {percent}"
        return percent

    @remote_method
    def count_down(self, start: int = 3) -> Iterator[int]:
        yield from range(start, -1, -1)

    @remote_method
    def fail(self) -> None:
        raise ValueError("no")


TYPES = {"Battery": Battery}
objects: dict[str, SyncableObject] = {}


def plain(value):
    """A value as JSON: bytes as `{"bytes": base64}`, sets sorted, structs as their fields."""
    if isinstance(value, bytes):
        return {"bytes": base64.b64encode(value).decode()}
    if isinstance(value, (set, frozenset)):
        return sorted(plain(v) for v in value)
    if isinstance(value, (list, tuple)):
        return [plain(v) for v in value]
    if isinstance(value, dict):
        return {str(k): plain(v) for k, v in value.items()}
    if isinstance(value, SyncableObject):
        return {"object": value.synq_absolute_path}
    if hasattr(value, "__dataclass_fields__"):
        # `fields()`, not `__dataclass_fields__`: the pseudo-fields of a syncable class
        # (`events`, the `synq_` options) are in the latter, and a signal group isn't JSON.
        return {f.name: plain(getattr(value, f.name)) for f in fields(value)}
    return value


def native(value):
    if isinstance(value, dict) and set(value) == {"bytes"}:
        return base64.b64decode(value["bytes"])
    return value


def say(word: str, value=None) -> None:
    print(word, json.dumps(plain(value)), flush=True)


def main() -> None:
    session = Session(
        base_topic="py",
        config={"connect": {"endpoints": [sys.argv[1]]}, "scouting": {"multicast": {"enabled": False}}},
    )
    session.as_default().__enter__()
    print("ready", flush=True)
    say("schema", {name: get_schema(t) for name, t in TYPES.items()})
    for line in sys.stdin:
        op = json.loads(line)
        try:
            run(op)
        except Exception as e:  # noqa: BLE001
            say("error", {"kind": type(e).__name__, "message": str(e)})


def run(op: dict) -> None:
    kind = op["op"]
    if kind in ("own", "mirror"):
        cls = TYPES.get(op.get("type")) or class_from_schema(op["schema"])
        name = op["name"]
        if kind == "own":
            obj = cls(op["topic"], synq_authoritive=True, **{k: native(v) for k, v in op.get("values", {}).items()})
        else:
            obj = cls.from_topic(op["topic"])
        objects[name] = obj
        def report(field: str):
            # A field's signal emits (new, old), so take the first value and name the field
            # itself: a default argument would be filled by the second value instead.
            def changed(*values: object) -> None:
                say("changed", [name, field, values[0]])

            return changed

        for f in op.get("watch", []):
            getattr(obj.events, f).connect(report(f))
        say("done", obj.synq_absolute_path)
    elif kind == "set":
        setattr(objects[op["name"]], op["field"], native(op["value"]))
        say("done")
    elif kind == "setsub":
        setattr(getattr(objects[op["name"]], op["field"]), op["sub"], native(op["value"]))
        say("done")
    elif kind == "get":
        say("value", getattr(objects[op["name"]], op["field"]))
    elif kind == "call":
        method = getattr(objects[op["name"]], op["method"])
        result = method(**op.get("args", {}))
        if op.get("stream"):
            result = list(result)
        say("result", result)
    elif kind == "close":
        objects.pop(op["name"]).close()
        say("done")
    elif kind == "exit":
        sys.exit(0)


if __name__ == "__main__":
    threading.current_thread().name = "peer"
    main()
