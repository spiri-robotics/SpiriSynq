"""A Python peer for the TypeScript package's tests, driven by JSON lines on stdin.

It owns and mirrors objects of the types below, or of types given by their schemas, and prints
what happens: `ready`, then a line per answer or event, each `<word> <JSON>`.
"""

import base64
import json
import sys
import threading
import time
from collections.abc import Iterator
from dataclasses import dataclass, field, fields

from inventory import Crate, Depot, Rack

from SpiriSynq import _core, qos
from SpiriSynq.link import Link
from SpiriSynq.remote_callables import Reply, remote_method, remote_method_raw
from SpiriSynq.schema import class_from_schema, get_schema
from SpiriSynq.session import Session
from SpiriSynq.syncable_objects import Sample, SubSyncableDataclass, SyncableObject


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

    @remote_method
    def wait(self, seconds: float = 1.0) -> None:
        time.sleep(seconds)


@dataclass
class Scene(SyncableObject):
    """A field whose own code sends the sample: `image` as bytes, `caption` the usual way.

    The TypeScript tests hold the same type with the hooks written in TypeScript, so each copy
    checks the other's encoding.
    """

    synq_type_id = "5b7d9f31-8c2a-4e6b-9d0f-3a5c7e9b1d2f:1"

    image: bytes = b""
    caption: str = ""

    def image_before_send(self, image: bytes, sample: Sample) -> None:
        # The bytes as they are, with an attachment that says how many there are.
        sample.send(image, encoding="image/jpeg", attachment=f"n={len(image)}".encode())

    def image_after_receive(self, sample: Sample) -> bytes:
        return b"py:" + sample.payload

    def caption_before_send(self, caption: str, sample: Sample) -> None:
        # Written the usual way, with this one value's QoS.
        sample.send_value(caption, qos=qos.background)

    def caption_after_receive(self, sample: Sample) -> str:
        return "py:" + sample.decode()


@dataclass
class Camera(SyncableObject):
    """Remote methods that carry their own bytes: `snapshot` answers with samples of its own,
    and `write` takes the sample the caller's `before_call` sent.

    The TypeScript tests hold the same two methods, with their hooks written in TypeScript, so
    each copy checks what the other sent: the key it filled, the encoding it kept, the bytes and
    the attachment that arrived.
    """

    synq_type_id = "3f0a1b2c-4d5e-4f60-9a7b-8c9d0e1f2a3b:1"

    taken_at: float = 0.0

    @remote_method_raw(key="shot/{which}")
    async def snapshot(self, query, which: str = "front", quality: int = 90):
        """Two replies: the image as it is, then a header naming what the query carried."""
        yield Reply(b"\xff\xd8jpeg\xff\xd9", encoding="image/jpeg", attachment=b"first")
        yield Reply.encode(_what_the_query_carried(query, which=which, quality=quality))

    @remote_method_raw(key="write/data/{path}")
    async def write(self, query, path: str):
        """One reply, written the usual way, naming what arrived."""
        yield Reply.encode(_what_the_query_carried(query, path=path))

    @remote_method
    def flash(self, times: int = 1) -> int:
        """An ordinary method beside the raw ones, so a caller's `before_call` can change the
        arguments on their way out."""
        self.taken_at += times
        return int(self.taken_at)


def _what_the_query_carried(query, **args) -> dict:
    """What an owner saw in its `Query`, as one value: the bytes and header as text."""
    return {
        "key": query.key,
        "parameters": dict(query.parameters),
        "payload": "" if query.payload is None else query.payload.decode(),
        "encoding": "" if query.encoding is None else query.encoding,
        "attachment": "" if query.attachment is None else query.attachment.decode(),
        **args,
    }


@dataclass
class Streamer(SyncableObject):
    """A field no mirror receives until it asks for that field by name.

    The TypeScript tests hold the same type, so each copy checks the other's subscribing and
    publishing of an on-demand field.
    """

    synq_type_id = "0f6b2d84-9c1a-4e73-b5d8-2a7c4e9f0b36:1"

    batch: int = 0
    frame: str = ""
    frame_on_demand = True


# What a Python hook read: each entry is one sample, so a TypeScript test can ask what arrived.
HOOKS: list[dict] = []


@dataclass
class Jpeg(SubSyncableDataclass):
    """A struct whose own field carries its sample: `data` travels as bytes of an encoding of its
    own.

    The TypeScript tests declare the same struct with its hooks written in TypeScript, so each copy
    checks what the other sent at the nested path `jpeg/data`. Its attachment names a field of the
    struct itself, which is what a struct's hook is given as `self`.
    """

    quality: int = 80
    data: bytes = b""
    data_on_demand = True

    def data_before_send(self, data: bytes, sample: Sample) -> None:
        sample.send(data, encoding="image/jpeg", attachment=f"py-q={self.quality}".encode())

    def data_after_receive(self, sample: Sample) -> bytes:
        HOOKS.append(
            {
                "field": "jpeg/data",
                "encoding": sample.encoding or "",
                "payload": sample.payload,
                "attachment": sample.attachment,
                "quality": self.quality,
            }
        )
        return b"py:" + sample.payload


@dataclass
class Photo(SyncableObject):
    """An object whose hook sits on a struct's field rather than on one of its own.

    `jpeg/data` is on demand as well, so only a mirror that asked for it by name hears the writes.
    """

    synq_type_id = "2b6d4f80-7c9e-4a13-85b7-6d0f2a4c8e93:1"

    jpeg: Jpeg = field(default_factory=Jpeg)


@dataclass
class Yard(SyncableObject):
    """An object whose fields hold other objects, so those fields travel as links.

    The TypeScript tests declare the same type, with the same link targets, so each copy checks what
    the other writes at a link field, in a list and in a map. `device` holds one object, `spares` a
    list and `spots` a map; all three are collections of links on the wire.
    """

    synq_type_id = "c8f1a63d-4b7e-49c2-a0d5-7e3b9f214c8a:1"

    name: str = ""
    device: Battery | None = None
    spares: list[Battery] = field(default_factory=list)
    spots: dict[str, Battery] = field(default_factory=dict)


@dataclass
class Twin(SyncableObject):
    """An object that can hold another of its own type: a link to the type itself.

    The TypeScript tests declare the same type, so each copy checks following a self-link the other
    wrote.
    """

    synq_type_id = "6d0b8f24-3a5c-47e1-9b6d-8c2f4a0e5b73:1"

    label: str = ""
    other: "Twin | None" = None


# The inventory types are owned by name, so their methods have Python code behind them.
TYPES = {
    "Battery": Battery,
    "Camera": Camera,
    "Crate": Crate,
    "Depot": Depot,
    "Photo": Photo,
    "Rack": Rack,
    "Scene": Scene,
    "Streamer": Streamer,
    "Twin": Twin,
    "Yard": Yard,
}
objects: dict[str, SyncableObject] = {}
watchers: dict[str, object] = {}
node: object | None = None  # the session's zenoh node, for watches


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
    if isinstance(value, Link):
        return {"link": value.topic}
    if isinstance(value, int) and not isinstance(value, bool) and abs(value) > 2**53 - 1:
        # Beyond what JSON numbers carry exactly in JavaScript: the digits as text.
        return {"bigint": str(value)}
    if hasattr(value, "__dataclass_fields__"):
        # `fields()`, not `__dataclass_fields__`: the pseudo-fields of a syncable class
        # (`events`, the `synq_` options) are in the latter, and a signal group isn't JSON.
        return {f.name: plain(getattr(value, f.name)) for f in fields(value)}
    return value


def native(value):
    """JSON as a Python value, at any depth: a link in a list needs converting too."""
    if isinstance(value, dict):
        if set(value) == {"bytes"}:
            return base64.b64decode(value["bytes"])
        if set(value) == {"link"}:
            return Link(value["link"])
        if set(value) == {"bigint"}:
            return int(value["bigint"])
        return {k: native(v) for k, v in value.items()}
    if isinstance(value, list):
        return [native(v) for v in value]
    return value


def schemas_of() -> dict[str, type]:
    """The peer's own types, by schema `$id`, so a built class can follow a link to one."""
    return {get_schema(cls)["$id"]: cls for cls in TYPES.values()}


def say(word: str, value=None) -> None:
    print(word, json.dumps(plain(value)), flush=True)


def main() -> None:
    global node
    session = Session(
        base_topic="py",
        config={
            "connect": {"endpoints": [sys.argv[1]]},
            "scouting": {"multicast": {"enabled": False}},
        },
    )
    session.as_default().__enter__()
    node = session.node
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
        cls = TYPES.get(op.get("type")) or class_from_schema(op["schema"], schemas_of())
        name = op["name"]
        if kind == "own":
            obj = cls(
                op["topic"],
                synq_authoritive=True,
                **{k: native(v) for k, v in op.get("values", {}).items()},
            )
        else:
            # `followLinks: false` asks for the links as they are, which is how a Python copy reads
            # what the other language wrote at a link field.
            obj = cls.from_topic(op["topic"], follow_links=op.get("followLinks", True))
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
    elif kind == "getsub":
        # A field of a struct field: `jpeg` then `data`.
        say("value", getattr(getattr(objects[op["name"]], op["field"]), op["sub"]))
    elif kind == "hooks":
        # What the Python hooks read since last asked, and the asking clears the list.
        # A callback may append while the report is being sent. Only drain this batch.
        batch = HOOKS.copy()
        del HOOKS[: len(batch)]
        say("hooks", batch)
    elif kind == "call":
        method = getattr(objects[op["name"]], op["method"])
        result = method(**native(op.get("args", {})))
        if op.get("stream"):
            result = list(result)
        say("result", result)
    elif kind == "close":
        objects.pop(op["name"]).close()
        say("done")
    elif kind == "alive":
        obj = objects[op["name"]]
        want, alive = op["alive"], obj.synq_alive
        for _ in range(100):
            if bool(alive) == want:
                break
            time.sleep(0.05)
            alive = obj.synq_alive
        say("alive", [op["name"], bool(alive)])
    elif kind == "raw":
        # A sample in an encoding of the caller's choosing, or one the copy can't parse: this is
        # what arrives for a field whose value travels as bytes.
        obj = objects[op["name"]]
        sample = _core.Sample(op["text"].encode(), op["encoding"])
        obj.synq_session.node.send_raw(obj._synq_id, type(obj).synq_key_of(op["field"]), sample)
        say("done")
    elif kind == "subscribe":
        # Hold a subscription to an on-demand field: its samples arrive only while someone asks.
        say("done", objects[op["name"]].synq_subscribe(op["field"]))
    elif kind == "unsubscribe":
        # The last hold lets go, and the owner stops publishing the field.
        say("done", objects[op["name"]].synq_unsubscribe(op["field"]))
    elif kind == "listeners":
        # What the owner answers: is anyone listening to this field right now?
        say("listeners", objects[op["name"]].synq_has_listeners(op["field"]))
    elif kind == "watchkey":
        # A bare watch on a key: how many puts one write actually makes.
        watchers[op["name"]] = node.watch(op["key"])
        say("done")
    elif kind == "samples":
        watch = watchers[op["name"]]
        seen = []
        while (sample := watch.recv(float(op.get("wait", 0.5)))) is not None:
            seen.append(sample.payload.decode())
        say("samples", seen)
    elif kind == "exit":
        sys.exit(0)


if __name__ == "__main__":
    threading.current_thread().name = "peer"
    main()
