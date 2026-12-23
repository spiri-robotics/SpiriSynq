"""`@on_change.owner`, `@on_change.mirror`, and signals on `events`."""

import dataclasses
from dataclasses import dataclass

import pytest

from SpiriSynq import on_change
from SpiriSynq.syncable_objects import SyncableObject

from .conftest import wait_for


@dataclass
class Battery(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000002:1"
    current_a: float = 0.0
    peak_current_a: float = 0.0
    smoothed_current_a: float = 0.0
    charge_mah: float = 0.0
    capacity_mah: float = 1.0
    percent: float = 0.0
    limit: int = 100

    @on_change.owner("current_a")
    def track_peak(self) -> None:
        if self.current_a > self.peak_current_a:
            self.peak_current_a = self.current_a

    @on_change.mirror("current_a")
    def smooth_current(self) -> None:
        self.smoothed_current_a = 0.5 * self.smoothed_current_a + 0.5 * self.current_a

    @on_change.owner("charge_mah", "capacity_mah")
    def update_percent(self) -> None:
        self.percent = 100 * self.charge_mah / self.capacity_mah

    @on_change.owner("limit")
    def clamp(self) -> None:
        self.limit = max(50, self.limit)  # sets its own field: doesn't run again


def test_a_callback_whose_signature_cannot_be_read_is_not_asked_for_its_trigger():
    """Some callables answer nothing to `inspect.signature`; those take the object alone.

    A callback written in C (a method of an extension type) has no Python signature, so
    `_wants_trigger` cannot look for its `trigger_field` keyword and treats it as one that
    didn't ask.
    """
    import math

    from SpiriSynq.callbacks import _wants_trigger

    assert not _wants_trigger(math.cos)  # a C callable: inspect raises ValueError
    assert not _wants_trigger(object())  # not callable at all: inspect raises TypeError


def test_owner_callbacks_run_however_a_field_changes(other):
    battery = Battery("battery", synq_authoritive=True)
    battery.current_a = 31.0
    assert battery.peak_current_a == 31.0
    battery.current_a = 12.0
    assert battery.peak_current_a == 31.0
    battery.charge_mah = 0.5
    assert battery.percent == 50.0
    battery.limit = 10
    assert battery.limit == 50
    mirror = Battery.from_topic("host/battery", session=other)
    mirror.current_a = 40.0  # a write from a mirror
    wait_for(lambda: battery.peak_current_a == 40.0)
    wait_for(lambda: mirror.peak_current_a == 40.0)


def test_an_owner_clamp_replaces_a_mirrors_write_everywhere(other):
    battery = Battery("battery", synq_authoritive=True)
    mirror = Battery.from_topic("host/battery", session=other)
    mirror.limit = 10  # under the floor the owner keeps
    wait_for(lambda: battery.limit == 50)  # the owner's callback clamps the write
    # The owner doesn't republish what it was given: it publishes what it settled on.
    wait_for(lambda: mirror.limit == 50)


def test_mirror_callbacks_change_only_that_mirror(other):
    battery = Battery("battery", synq_authoritive=True)
    mirror = Battery.from_topic("host/battery", session=other)
    battery.current_a = 10.0
    wait_for(lambda: mirror.smoothed_current_a == 5.0)
    assert battery.smoothed_current_a == 0.0
    battery.peak_current_a = 0.0
    battery.smoothed_current_a = 1.0  # the owner's value replaces the mirror's
    wait_for(lambda: mirror.smoothed_current_a == 1.0)


mirror_runs: list[int] = []
# What the callback below ran for: kept outside the object, so none of it travels the network.


@dataclass
class Watched(SyncableObject):
    """A mirror callback that only records what it ran for."""

    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000009:1"
    n: int = 0

    @on_change.mirror("n")
    def note(self) -> None:
        mirror_runs.append(self.n)


def test_a_mirrors_callback_runs_for_the_state_it_fetches(other):
    """A mirror's callback runs for the value its fetch brings, and sees only what that fetch
    left. The TypeScript binding fills the field before any callback runs instead: each pins its own
    way, and neither drops a change that arrives later."""
    source = Watched("watched", synq_authoritive=True, n=12)
    mirror_runs.clear()
    mirror = Watched.from_topic("host/watched", session=other)
    wait_for(lambda: mirror_runs == [12])  # the fetch alone ran it, with the fetched value
    assert mirror.n == 12
    source.n = 20
    wait_for(lambda: mirror_runs == [12, 20])  # and the change that came after ran too


def test_signals_on_events(other):
    battery = Battery("battery", synq_authoritive=True)
    mirror = Battery.from_topic("host/battery", session=other)
    seen = []
    mirror.events.limit.connect(seen.append)
    battery.limit = 70
    wait_for(lambda: seen == [70])


def test_a_callback_needs_a_field():
    with pytest.raises(TypeError, match="at least one field"):
        on_change.owner()(lambda self, value: None)
    assert Battery.track_peak.fields == ("current_a",)


def test_a_callback_is_still_a_method():
    battery = Battery("battery", synq_authoritive=True)
    battery.current_a = 99.0
    assert battery.peak_current_a == 99.0
    battery.peak_current_a = 0.0  # the callback watches current_a, so this write stands
    battery.track_peak()  # called directly, it reads the object like any other method
    assert battery.peak_current_a == 99.0


def test_a_mirrors_signal_handler_can_set_an_owners_fields(other):
    """A handler runs while the mirror applies its change: the owner it writes to still
    publishes, as the change is the mirror's, not the owner's."""
    source = Battery("source", synq_authoritive=True)
    relay = Battery("relay", synq_authoritive=True)
    watched = Battery.from_topic("host/source")
    watched.events.limit.connect(lambda value: setattr(relay, "limit", value))
    far = Battery.from_topic("host/relay", session=other)
    source.limit = 80
    wait_for(lambda: relay.limit == 80)
    wait_for(lambda: far.limit == 80)


@dataclass
class Relay(SyncableObject):
    """Two callbacks over two fields: one takes the field that triggered it, and the next reads what
    the one before left."""

    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000006:1"
    a: int = 0
    b: int = 0
    total: int = 0
    seen: list = dataclasses.field(default_factory=list)

    @on_change.owner("a", "b")
    def note(self, trigger_field: str) -> None:
        self.seen.append(trigger_field)

    @on_change.owner("a")
    def double(self) -> None:
        self.b = 2 * self.a

    @on_change.owner("b")
    def add_up(self) -> None:
        self.total = self.a + self.b  # what `double` just set, read from the object


@dataclass
class Loose(SyncableObject):
    """A handler that takes anything, so it gets the field name too."""

    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000007:1"
    n: int = 0
    seen: dict = dataclasses.field(default_factory=dict)

    @on_change.owner("n")
    def record(self, **extra) -> None:
        self.seen = extra


@dataclass
class Behind(SyncableObject):
    """A handler still written the old way, taking the value: this release gives it none."""

    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000008:1"
    n: int = 0

    @on_change.owner("n")
    def old(self, value) -> None:
        pass


def test_a_handler_watches_the_object_not_the_value():
    relay = Relay("relay", synq_authoritive=True)
    relay.a = 3
    # `double` set b from a, and `add_up` read both off the object: what an earlier callback left is
    # what the next one sees.
    assert (relay.b, relay.total) == (6, 9)


def test_the_field_that_triggered_a_handler_comes_only_to_one_that_asks():
    relay = Relay("relay", synq_authoritive=True)
    relay.a = 1  # `note` watches both fields and names the one that changed
    assert relay.seen == ["a", "b"]  # `double` set b, which triggered the same handler again
    loose = Loose("loose", synq_authoritive=True)
    loose.n = 2  # a handler taking **extra gets the field name too
    assert loose.seen == {"trigger_field": "n"}


def test_a_handler_written_for_the_value_is_no_use():
    behind = Behind("behind", synq_authoritive=True)
    with pytest.raises(Exception, match=r"missing 1 required positional argument: 'value'"):
        behind.n = 1
