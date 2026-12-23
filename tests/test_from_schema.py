"""`class_from_schema`: a type built from its exported schema, as generated code builds it."""

import dataclasses
import inspect
from collections.abc import AsyncIterator, Iterator
from dataclasses import dataclass, field
from typing import Any, Literal, get_args

import pytest

from SpiriSynq import on_change, qos, wasm
from SpiriSynq.link import Link
from SpiriSynq.remote_callables import remote_method
from SpiriSynq.schema import (
    JSON_SCHEMA_DIALECT,
    _settings,
    class_from_schema,
    classes_from_schemas,
    get_schema,
)
from SpiriSynq.syncable_objects import SubSyncableDataclass, SyncableObject, _plan
from SpiriSynq.values import hints_of

from .conftest import wait_for


class Frame(str):
    yaml_tag = "!Frame"


@dataclass
class Gps(SubSyncableDataclass):
    latitude: float = 0.0
    longitude: float = 0.0
    latitude_qos = qos.interactive_high


@dataclass(frozen=True)
class Place:
    name: str = "dock"
    floor: int = 1


@dataclass
class Camera(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000071:1"
    exposure: float = 0.01


@dataclass
class Rover(SyncableObject):
    """A rover, declared here and built elsewhere from its schema."""

    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000070:1"
    speed: float = 1.5
    armed: bool = False
    blob: bytes = b"\x00\x01"
    counts: dict[int, float] = field(default_factory=dict)
    tags: set[str] = field(default_factory=set)
    pair: tuple[int, str] = (1, "a")
    nothing: tuple[()] = ()
    mode: Literal["drive", "park"] = "park"
    frame: Frame = Frame("ENU")
    alt: int | str = 3
    gps: Gps | None = None
    place: Place = Place()
    camera: Camera | None = None
    buddy: "Rover | None" = None
    anything: Any = None
    video: bytes = b""
    log: str = ""
    limit: int = 100
    code: str = ""
    smoothed: float = 0.0
    no_default: int = field(default_factory=lambda: 7)
    maybe_list: list[int] | None = field(default_factory=list)

    speed_qos = qos.data_high
    speed_reliability = qos.reliable
    limit_ignore_incoming = True
    log_lazy = True
    log_ignore_incoming = True
    video_on_demand = True
    synq_skip_rehydrate = {"log"}

    @property
    @wasm.python
    def fast(self) -> bool:
        return self.speed > 2

    @wasm.python
    def scaled(self, factor: float = 2.0) -> float:
        return self.speed * factor

    @wasm.python
    def code_before_send(self, value, sample):
        sample.send(value.encode(), encoding="text/plain")

    @wasm.python
    def code_after_receive(self, sample):
        return sample.payload.decode().upper()

    @on_change.mirror("speed")
    @wasm.python
    def smooth(self, value: float) -> None:
        self.smoothed = value / 2

    @remote_method
    def set_limit(self, percent: int, hard: bool = False) -> int:
        self.limit = percent
        return percent

    @remote_method
    def count_down(self, start: int = 3) -> Iterator[int]:
        yield from range(start, -1, -1)

    @remote_method(key="read/{path:**}")
    def read(self, path: str) -> str:
        return path.upper()

    @remote_method
    def history(self, minutes: int) -> list[float]:
        return [1.0] * minutes

    @history.after_call
    @wasm.python
    async def history(self, replies) -> AsyncIterator[list[float]]:
        async for reply in replies:
            yield [v + 1 for v in reply.decode()]


@pytest.fixture(scope="module")
def built():
    return class_from_schema(get_schema(Rover), links={get_schema(Camera)["$id"]: Camera})


def test_it_serves_the_schema_it_was_built_from(built):
    assert get_schema(built) is get_schema(Rover)
    assert built.__name__ == "Rover" and built.__doc__.startswith("A rover")


def test_its_fields_have_the_declared_types(built):
    hints = hints_of(built)
    assert hints["speed"] is float and hints["armed"] is bool and hints["blob"] is bytes
    assert hints["counts"] == dict[int, float] and hints["tags"] == set[str]
    assert hints["pair"] == tuple[int, str] and hints["nothing"] == tuple[()]
    assert hints["mode"] == Literal["drive", "park"] and hints["anything"] is Any
    assert hints["frame"].yaml_tag == "!Frame" and issubclass(hints["frame"], str)
    assert set(get_args(hints["alt"])) == {int, str}
    gps, none = get_args(hints["gps"])
    assert issubclass(gps, SubSyncableDataclass) and none is type(None)
    assert hints_of(gps)["latitude"] is float
    assert dataclasses.is_dataclass(hints["place"]) and hints["place"].yaml_tag == "!Place"
    assert get_args(hints["camera"])[0] is Camera
    assert get_args(hints["buddy"])[0] is built  # a link to its own type


def test_its_fields_have_the_declared_defaults(built):
    defaults = {}
    for f in dataclasses.fields(built):
        if f.default is not dataclasses.MISSING:
            defaults[f.name] = f.default
        elif f.default_factory is not dataclasses.MISSING:
            defaults[f.name] = f.default_factory()
    assert defaults["speed"] == 1.5 and defaults["blob"] == b"\x00\x01"
    assert defaults["tags"] == set() and defaults["counts"] == {}
    assert defaults["pair"] == (1, "a") and defaults["alt"] == 3
    assert defaults["place"] == defaults["place"].__class__(name="dock", floor=1)
    assert defaults["frame"] == "ENU"
    assert defaults["no_default"] is None  # a factory the schema can't carry
    assert defaults["maybe_list"] == []


def test_its_fields_have_the_declared_settings(built):
    for path, original in _plan(Rover).items():
        mine = _plan(built)[path]
        assert mine.key == original.key, path
        mine.options(), original.options()  # both valid
        name = path.rsplit("/", 1)[-1]
        assert _settings(mine.owner, name) == _settings(original.owner, name), path
        assert mine.hooked == original.hooked, path
    assert _plan(built)["video"].key == "@video"
    assert built.synq_skip_rehydrate == {"log"}


def test_settings_travel_in_the_schema():
    properties = get_schema(Rover)["properties"]
    assert properties["speed"]["x-priority"] == "data_high"
    assert properties["speed"]["x-reliable"] is True
    assert properties["limit"]["x-ignore-incoming"] is True
    assert properties["log"]["x-lazy"] is True
    assert "x-priority" not in properties["armed"]  # defaults are left out
    gps = get_schema(Rover)["$defs"]["Gps"]["properties"]
    assert gps["latitude"]["x-priority"] == "interactive_high"


def test_it_mirrors_the_declared_type(built, other):
    rover = Rover(
        "rover",
        synq_authoritive=True,
        tags={"x"},
        counts={2: 0.5},
        gps=Gps(latitude=45.0),
        code="hello",
        speed=3.0,
    )
    mirror = built.from_topic("host/rover", session=other)
    assert mirror.tags == {"x"} and mirror.counts == {2: 0.5}
    assert mirror.gps.latitude == 45.0 and type(mirror.gps).__name__ == "Gps"
    assert mirror.place.name == "dock" and isinstance(mirror.frame, str)
    assert mirror.code == "HELLO"  # its WASM after_receive decodes the field
    assert mirror.fast is True and mirror.scaled(factor=3.0) == 9.0  # WASM code, run here
    rover.speed = 4.0
    wait_for(lambda: mirror.smoothed == 2.0)  # its WASM mirror callback ran
    assert mirror.set_limit(percent=60) == 60 and rover.limit == 60
    assert list(mirror.count_down(start=2)) == [2, 1, 0]
    assert mirror.read(path="logs/today") == "LOGS/TODAY"
    assert mirror.history(minutes=2) == [2.0, 2.0]  # its WASM after_call
    mirror.armed = True
    wait_for(lambda: rover.armed)
    rover.close()


def test_it_cant_own_an_object_whose_methods_it_has_no_code_for(built):
    with pytest.raises(TypeError, match="no code to answer its remote methods"):
        built("rover", synq_authoritive=True)
    with pytest.raises(NotImplementedError, match="only the project that declared it"):
        built.set_limit.func(None, percent=1)
    with pytest.raises(NotImplementedError):
        list(built.count_down.func(None))


@dataclass
class Beacon(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000072:1"
    level: int = 1
    target: Rover | None = None


def test_a_type_without_remote_methods_can_own(other):
    built = class_from_schema(get_schema(Beacon))
    hints = hints_of(built)
    assert get_args(hints["target"])[0] is Link  # a link to a type it wasn't given
    beacon = built("beacon", synq_authoritive=True, level=5)
    mirror = Beacon.from_topic("host/beacon", session=other)
    assert mirror.level == 5
    beacon.close()


def test_schemas_written_by_hand():
    built = class_from_schema(
        {
            "$schema": JSON_SCHEMA_DIALECT,
            "x-spirisynq-schema": 3,
            "$id": "urn:uuid:1a2b3c4d-0000-4000-8000-000000000073:1",
            "title": "not an identifier",
            "properties": {
                "options": {"$ref": "#/$defs/Options"},
                "spec": {"$ref": JSON_SCHEMA_DIALECT},
                "maybe": {"type": ["integer", "null"], "default": 2},
                "one": {"anyOf": [{"type": "string"}]},
                "only": {"type": ["string"]},
                "free": True,
                "link": {"type": "string", "x-yaml-tag": "!Link"},
                "count": {"type": "integer", "x-yaml-tag": "!Count"},
                "ratio": {"type": "number", "x-yaml-tag": "!!float"},
                "odd": {"type": "something"},
                "nested": {"$ref": "#/$defs/Node"},
            },
            "$defs": {
                "Options": {"type": "object", "properties": {}, "required": []},
                "Node": {
                    "type": "object",
                    "x-yaml-tag": "!Node",
                    "properties": {"next": {"anyOf": [{"$ref": "#/$defs/Node"}, {"type": "null"}]}},
                },
            },
        }
    )
    hints = hints_of(built)
    assert built.__name__ == "Untyped"
    assert hints["options"] is dict and hints["spec"] is dict
    assert set(get_args(hints["maybe"])) == {int, type(None)}
    assert hints["one"] is str and hints["only"] is str and hints["free"] is Any
    assert hints["link"] is Link and hints["odd"] is Any
    assert hints["count"].yaml_tag == "!Count" and issubclass(hints["count"], int)
    assert hints["ratio"] is float  # a core tag is no local tag
    node = hints["nested"]
    assert get_args(hints_of(node)["next"])[0] is node  # a dataclass that holds itself


@dataclass
class Dock(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000075:1"
    docked: "Truck | None" = None


@dataclass
class Truck(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000076:1"
    home: Dock | None = None
    camera: Camera | None = None

    @remote_method
    def go_to(self, dock: Dock | None = None) -> "Truck | None":
        return None


def test_types_that_link_to_each_other_are_built_together():
    camera_id = get_schema(Camera)["$id"]
    classes = classes_from_schemas([get_schema(Dock), get_schema(Truck)], links={camera_id: Camera})
    dock, truck = classes[get_schema(Dock)["$id"]], classes[get_schema(Truck)["$id"]]
    assert get_args(hints_of(dock)["docked"])[0] is truck
    assert get_args(hints_of(truck)["home"])[0] is dock
    assert get_args(hints_of(truck)["camera"])[0] is Camera
    signature = inspect.signature(truck.go_to.func)
    assert get_args(signature.parameters["dock"].annotation)[0] is dock
    assert get_args(truck.go_to.func.__annotations__["return"])[0] is truck
