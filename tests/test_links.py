"""Links: fields holding other syncable objects, and mirrors following them."""

import asyncio
import threading
from dataclasses import dataclass, field

import pytest
from loguru import logger

from SpiriSynq import _core
from SpiriSynq.link import Link, ObjectNotFound, check_topic
from SpiriSynq.syncable_objects import SyncableObject

from .conftest import wait_for


@dataclass
class Camera(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000003:1"
    exposure: float = 0.01


@dataclass
class Robot(SyncableObject):
    synq_type_id = "1a2b3c4d-0000-4000-8000-000000000004:1"
    camera: Camera | None = None
    cameras: dict[str, Camera] = field(default_factory=dict)
    spares: list[Camera] = field(default_factory=list)
    anything: Link | None = None


def test_a_mirror_follows_links(other):
    robot = Robot("robot", synq_authoritive=True)
    camera = Camera("robot/camera", synq_authoritive=True, exposure=0.02)
    robot.camera = camera
    robot.cameras = {"front": camera}
    robot.spares = [camera]
    robot.anything = Link.to(camera)
    mirror = Robot.from_topic("host/robot", session=other)
    assert isinstance(mirror.camera, Camera) and not mirror.camera.synq_authoritive
    assert mirror.cameras["front"] is mirror.camera
    assert mirror.spares[0] is mirror.camera
    assert mirror.anything == Link("host/robot/camera")
    wait_for(lambda: mirror.camera.exposure == 0.02)
    camera.exposure = 0.5
    wait_for(lambda: mirror.camera.exposure == 0.5)
    robot.camera = Link("host/robot/other")
    wait_for(lambda: isinstance(mirror.camera, ObjectNotFound))
    assert mirror.camera.topic == "host/robot/other"
    with pytest.raises(TimeoutError):
        mirror.camera.rebind(timeout=0.3)
    second = Camera("robot/other", synq_authoritive=True, exposure=0.7)
    found = mirror.camera.rebind()
    assert mirror.camera is found and found.exposure == 0.7
    second.close()


@dataclass
class Tripod(SyncableObject):
    """Another type entirely: it serves a topic a `Camera` link points at."""

    synq_type_id = "1a2b3c4d-0000-4000-8000-00000000000c:1"
    legs: int = 3


def test_a_refused_state_fetch_says_why_it_was(other):
    tripod = Tripod("robot/tripod", synq_authoritive=True, legs=4)
    with pytest.raises(TimeoutError) as got:
        Camera.from_topic("host/robot/tripod", session=other, timeout=1.0)
    why = str(got.value)
    assert "wrong type" in why, why
    assert "1a2b3c4d-0000-4000-8000-00000000000c" in why  # what serves the topic
    assert "1a2b3c4d-0000-4000-8000-000000000003" in why  # what was asked for
    with pytest.raises(TimeoutError) as got:
        Camera.from_topic("host/robot/gone", session=other, timeout=0.3)
    assert "nobody served host/robot/gone in time" in str(got.value)

    # A mirror nobody opened through a link keeps its own defaults: the short fetch ends with the
    # reason recorded, and no placeholder is placed for a field that never held the link.
    loose = Camera.from_topic("host/robot/tripod", session=other, wait=False)
    wait_for(lambda: loose._synq_refused is not None)
    assert loose.exposure == 0.01  # the Camera default, not anything of the Tripod
    loose.close()
    tripod.close()


@pytest.fixture
def loop():
    """An event loop on a thread of its own, as tests/test_delivery.py runs one."""
    loop = asyncio.new_event_loop()
    thread = threading.Thread(target=loop.run_forever, name="loop", daemon=True)
    thread.start()
    yield loop
    loop.call_soon_threadsafe(loop.stop)
    thread.join()


def test_the_async_form_reports_the_refusal_too(other, open_session, loop):
    tripod = Tripod("robot/tripod", synq_authoritive=True, legs=4)
    s = open_session("looped", loop=loop)

    async def main():
        with pytest.raises(TimeoutError) as got:
            await Camera.from_topic.as_async("host/robot/tripod", session=s, timeout=1.0)
        return str(got.value)

    why = asyncio.run(main())
    assert "wrong type" in why, why
    tripod.close()


def test_a_link_to_another_type_is_refused_and_reported(other):
    robot = Robot("robot", synq_authoritive=True)
    tripod = Tripod("robot/tripod", synq_authoritive=True, legs=4)
    mirror = Robot.from_topic("host/robot", session=other)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    # `camera` names a Camera and now points at a Tripod. The state fetch says what type it wants,
    # so the owner of that topic refuses it: nothing of the Tripod is applied, the field holds a
    # placeholder, and the reason arrives as bad data on the field the link sits in (#388893e).
    warnings: list[str] = []
    handler = logger.add(warnings.append, level="WARNING", format="{message}")
    try:
        # This is a live update. Wait for the subscription to reach the owner.
        wait_for(lambda: robot.synq_has_listeners("camera"))
        robot.camera = Link("host/robot/tripod")
        wait_for(lambda: isinstance(mirror.camera, ObjectNotFound))
        wait_for(lambda: len(bad) > 0)
    finally:
        logger.remove(handler)
    # What was dropped is the object's state, and the log says so rather than naming no field.
    assert any("dropped the state it was offered: wrong type:" in w for w in warnings)
    assert not any("for :" in w for w in warnings)
    assert mirror.camera.topic == "host/robot/tripod"
    path, reason = bad[0]
    assert path == "camera"
    assert "wrong type" in reason
    assert "1a2b3c4d-0000-4000-8000-00000000000c" in reason  # what serves the topic
    assert "1a2b3c4d-0000-4000-8000-000000000003" in reason  # what was asked for
    with pytest.raises(TimeoutError):
        mirror.camera.rebind(timeout=0.5)

    tripod.close()
    robot.close()


def test_links_can_be_left_unfollowed(other):
    robot = Robot("robot", synq_authoritive=True)
    camera = Camera("robot/camera", synq_authoritive=True, exposure=0.3)
    robot.camera = camera
    mirror = Robot.from_topic("host/robot", session=other, follow_links=False)
    assert mirror.camera == Link("host/robot/camera")
    resolved = mirror.camera.resolve(Camera, session=other)
    assert resolved.exposure == 0.3


def test_a_link_to_a_closed_mirror_is_made_again(other):
    robot = Robot("robot", synq_authoritive=True)
    camera = Camera("robot/camera", synq_authoritive=True)
    robot.camera = camera
    mirror = Robot.from_topic("host/robot", session=other)
    first = mirror.camera
    first.close()
    robot.camera = None
    wait_for(lambda: mirror.camera is None)
    robot.camera = camera
    wait_for(lambda: mirror.camera is not None)
    assert mirror.camera is not first


def test_links_must_be_absolute_topics():
    for bad in ["./camera", "a/../b", "", "a/*", "a//b"]:
        with pytest.raises(ValueError):
            Link(bad)
    assert check_topic("a/b") == "a/b"
    with pytest.raises(ValueError, match="can't be in a key"):
        check_topic("a$b")


def test_a_not_found_for_a_mirror_already_replaced(other):
    robot = Robot("robot", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot", session=other)
    stray = Camera.from_topic("host/nowhere", session=other, wait=False)
    mirror._synq_not_found("camera", stray)  # not one of its links: nothing to do
    assert mirror.camera is None
    _ = (_core, robot)


def test_links_in_collections_that_cant_be_followed(other):
    robot = Robot("robot", synq_authoritive=True)
    camera = Camera("robot/camera", synq_authoritive=True)
    robot.spares = [Link("host/missing/a"), camera]
    robot.cameras = {"x": Link("host/missing/b")}
    mirror = Robot.from_topic("host/robot", session=other)
    wait_for(lambda: isinstance(mirror.spares[0], ObjectNotFound))
    wait_for(lambda: isinstance(mirror.cameras["x"], ObjectNotFound))
    assert isinstance(mirror.spares[1], Camera)


def test_one_topic_linked_from_two_places_is_refused_in_both(other):
    """Two fields whose links name one topic: each place gets a placeholder and a reason.

    Fields follow their links, so one mirror can sit in a list slot and a map entry at once. When
    the owner refuses that state fetch, both places have to say so (#388893e, #cddf760): before
    this, only the field recorded first got its placeholder and reported, and the other kept a
    mirror filled with class defaults. Rebinding one placeholder fills only its own place: the
    other is a value of its own, and asking for it is the holder's business.
    """
    tripod = Tripod("robot/tripod", synq_authoritive=True, legs=4)
    robot = Robot("robot/shelf", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf", session=other)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    robot.spares = [Link("host/robot/tripod")]
    wait_for(lambda: len(bad) == 1)  # the list slot noticed
    robot.cameras = {"front": Link("host/robot/tripod")}
    wait_for(lambda: len(bad) == 2 and len(mirror.spares) == 1 and len(mirror.cameras) == 1)
    assert sorted(path for path, _ in bad) == ["cameras", "spares"], bad
    for _, reason in bad:
        assert "wrong type" in reason, reason
        assert "1a2b3c4d-0000-4000-8000-00000000000c" in reason  # the Tripod that serves the topic
        assert "1a2b3c4d-0000-4000-8000-000000000003" in reason  # the Camera the field names

    def placeholders() -> bool:
        return isinstance(mirror.spares[0], ObjectNotFound) and isinstance(
            mirror.cameras["front"], ObjectNotFound
        )

    wait_for(placeholders)
    for slot in (mirror.spares[0], mirror.cameras["front"]):
        with pytest.raises(TimeoutError) as got:
            slot.rebind(timeout=0.5)
        assert "wrong type" in str(got.value), str(got.value)

    tripod.close()
    robot.close()
    mirror.close()


def test_a_followed_link_keeps_its_mirror_when_its_owner_goes_away(other):
    """A target that closes after its state landed keeps its mirror: no placeholder, no notice.

    Gate on a value that only arrives with state: `_synq_mirror_of` makes the linked mirror with
    `from_topic(wait=False)`, so an `isinstance` check says nothing about a finished fetch
    (#53a188b). Once the state is in, closing the target leaves the mirror where it was, with its
    last values, and `synq_alive` turns false. A target that never answered is different: the
    field holds a placeholder you can rebind (#388893e, pinned by `test_a_mirror_follows_links`).
    TypeScript behaves the same way, pinned in `ts/test/links.test.ts`.
    """
    camera = Camera("robot/cam9", synq_authoritive=True, exposure=0.3)
    robot = Robot("robot/shelf8", synq_authoritive=True)
    robot.camera = Link("host/robot/cam9")
    mirror = Robot.from_topic("host/robot/shelf8", session=other)
    wait_for(lambda: getattr(mirror.camera, "exposure", None) == 0.3)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    camera.close()
    wait_for(lambda: not mirror.camera.synq_alive)
    assert isinstance(mirror.camera, Camera), type(mirror.camera)
    assert mirror.camera.exposure == 0.3  # the last value it had, kept

    with pytest.raises(AssertionError):  # a gone target is not bad incoming data: stays quiet
        wait_for(lambda: len(bad) > 0, 1.0)

    robot.close()
    mirror.close()


def test_two_entries_of_one_list_naming_one_topic_share_their_placeholder(other, monkeypatch):
    """Two links to one topic in one list: both slots get a placeholder, one rebind fills both.

    A field is fetched once per topic it names, so the two entries share one mirror and then one
    placeholder: `_synq_replace` swaps every occurrence of the value it is given (#cddf760). Nobody
    serving that topic is not bad data, so no notice arrives (#388893e). This is what the guide
    rests on when it says one list can hold two links to one topic.
    """
    replace = Robot._synq_replace
    ready = []

    def observe(self, path, old, new):
        if isinstance(new, ObjectNotFound):
            ready.append(callable(getattr(new, "_rebind", None)))
        return replace(self, path, old, new)

    monkeypatch.setattr(Robot, "_synq_replace", observe)
    robot = Robot("robot/shelf9", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf9", session=other)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    robot.spares = [Link("host/robot/gone"), Link("host/robot/gone")]
    wait_for(lambda: len(mirror.spares) == 2 and isinstance(mirror.spares[0], ObjectNotFound))
    wait_for(lambda: isinstance(mirror.spares[1], ObjectNotFound))
    assert mirror.spares[0] is mirror.spares[1]  # one fetch per topic, so one placeholder for both
    assert ready == [True]

    camera = Camera("robot/gone", synq_authoritive=True, exposure=0.2)
    found = mirror.spares[0].rebind()
    assert found.exposure == 0.2
    wait_for(lambda: mirror.spares[1] is found and isinstance(mirror.spares[0], Camera))

    assert bad == [], bad  # nobody served it, which is not bad incoming data
    camera.close()
    robot.close()
    mirror.close()


def test_a_placeholder_left_by_a_closed_target_rebinds_to_a_new_owner(other):
    """A closed target leaves a placeholder you can rebind, and the next owner fills it.

    The object at the topic lived first and then closed, so the field faces the trail of a real
    object rather than nothing: it becomes an `ObjectNotFound` naming that topic, and `rebind()`
    fills it from whoever answers next (#5862284). A topic nobody served is pinned by
    `test_a_mirror_follows_links`; a target that died after its state arrived keeps its mirror in
    #53a188b. TypeScript behaves the same way, pinned in `ts/test/links.test.ts`.
    """
    dead = Camera("robot/cam6", synq_authoritive=True, exposure=0.5)
    dead.close()
    robot = Robot("robot/shelf6", synq_authoritive=True)
    robot.camera = Link("host/robot/cam6")
    mirror = Robot.from_topic("host/robot/shelf6", session=other)
    wait_for(lambda: isinstance(mirror.camera, ObjectNotFound), 8.0)
    assert mirror.camera.topic == "host/robot/cam6"

    fresh = Camera("robot/cam6", synq_authoritive=True, exposure=0.9)
    found = mirror.camera.rebind()
    assert mirror.camera is found and found.exposure == 0.9

    fresh.close()
    robot.close()
    mirror.close()


def test_a_placeholder_whose_topic_is_taken_by_another_type_keeps_its_placeholder(other):
    """A foreign type at a placeholder's topic changes nothing by itself; rebind names the refusal.

    The target closed first, so the field holds an `ObjectNotFound`. When another type then
    serves that topic, no fetch goes out on its own - what the guide calls "not retried on its
    own" - so no bad-data record arrives and the placeholder stays (#93739d7). An explicit
    `rebind()` gets the answer: a `TimeoutError` carrying both type ids, as #3686c5e pinned for
    `from_topic`.
    TypeScript behaves the same way, pinned in `ts/test/links.test.ts`.
    """
    dead = Camera("robot/cam5", synq_authoritive=True, exposure=0.5)
    dead.close()
    robot = Robot("robot/shelf5", synq_authoritive=True)
    robot.camera = Link("host/robot/cam5")
    mirror = Robot.from_topic("host/robot/shelf5", session=other)
    wait_for(lambda: isinstance(mirror.camera, ObjectNotFound), 8.0)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    tripod = Tripod("robot/cam5", synq_authoritive=True, legs=4)
    with pytest.raises(AssertionError):  # a new owner at that topic starts nothing: stays quiet
        wait_for(lambda: len(bad) > 0, 1.0)

    with pytest.raises(TimeoutError) as got:
        mirror.camera.rebind(timeout=1.0)
    why = str(got.value)
    assert "wrong type" in why, why
    assert "1a2b3c4d-0000-4000-8000-00000000000c" in why  # what serves the topic now
    assert "1a2b3c4d-0000-4000-8000-000000000003" in why  # what the field asked for
    assert isinstance(mirror.camera, ObjectNotFound), type(mirror.camera)

    tripod.close()
    robot.close()
    mirror.close()


def test_a_kept_copy_reads_alive_again_when_another_type_takes_the_topic(other):
    """Sharp edge, recorded: `synq_alive` speaks for the key, not for the object copied.

    The followed owner closes, and the field keeps its copy with its last value (#53a188b). An
    object of another type then takes that topic: liveliness for the key comes back, and the
    stale copy reads alive again. Nothing is fetched, no notice arrives, and a live mirror has
    no `rebind` to reach the new object: `alive` speaks for the key, and #4f9dcbb settled that as
    its meaning. Asking again is how a reader picks the new holder up - `from_topic` names the type
    refusal. TypeScript reads the same way, pinned in its links tests.
    """
    camera = Camera("robot/cam4", synq_authoritive=True, exposure=0.3)
    robot = Robot("robot/shelf4", synq_authoritive=True)
    robot.camera = Link("host/robot/cam4")
    mirror = Robot.from_topic("host/robot/shelf4", session=other)
    wait_for(lambda: getattr(mirror.camera, "exposure", None) == 0.3)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    camera.close()
    wait_for(lambda: not mirror.camera.synq_alive)  # the copy stays, and says it is stale
    assert mirror.camera.exposure == 0.3

    tripod = Tripod("robot/cam4", synq_authoritive=True, legs=5)
    wait_for(lambda: mirror.camera.synq_alive)  # liveliness returned for the key alone
    assert isinstance(mirror.camera, Camera), type(mirror.camera)
    assert mirror.camera.exposure == 0.3  # values nobody serves any more

    with pytest.raises(AssertionError):  # nothing was fetched, so there is nothing to report
        wait_for(lambda: len(bad) > 0, 1.0)

    # A live copy has no `rebind`, so ask again: the fetch names the type it wants (#4f9dcbb).
    with pytest.raises(TimeoutError, match="wrong type"):
        Camera.from_topic("host/robot/cam4", session=other, timeout=1.0)

    tripod.close()
    robot.close()
    mirror.close()


def test_an_orphaned_copy_adopts_a_new_owner_of_its_own_type(other):
    """A new object of the same type at that topic takes the copy over: values flow on, no notice.

    The first owner closes and the field keeps its stale copy (#53a188b). When another `Camera`
    takes that topic, the mirror reads its state, `synq_alive` returns, and later puts from the new
    owner keep arriving at the same copy: a restarted object carries on through the mirror it
    already has (#7ac6839). Nothing reports a takeover - it is not bad data. #4f9dcbb holds the
    case where the new holder is of another type and the copy is not taken over. TypeScript, too.
    """
    camera = Camera("robot/cam3", synq_authoritive=True, exposure=0.3)
    robot = Robot("robot/shelf3", synq_authoritive=True)
    robot.camera = Link("host/robot/cam3")
    mirror = Robot.from_topic("host/robot/shelf3", session=other)
    wait_for(lambda: getattr(mirror.camera, "exposure", None) == 0.3)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    camera.close()
    wait_for(lambda: not mirror.camera.synq_alive)
    assert mirror.camera.exposure == 0.3  # stale, and saying so

    fresh = Camera("robot/cam3", synq_authoritive=True, exposure=0.7)
    wait_for(lambda: mirror.camera.exposure == 0.7)  # the new owner's state arrives in that copy
    assert mirror.camera.synq_alive

    fresh.exposure = 0.9
    wait_for(lambda: mirror.camera.exposure == 0.9)  # and it keeps following the new owner

    with pytest.raises(AssertionError):  # a takeover is not bad data: nothing to report
        wait_for(lambda: len(bad) > 0, 1.0)

    fresh.close()
    robot.close()
    mirror.close()


def test_a_collection_entry_adopts_a_new_owner_of_its_own_type(other):
    """A list entry or a map key keeps following its topic across a takeover, like a plain field.

    One topic is linked from `spares[0]` and from `cameras["front"]`. Closing that owner leaves both
    entries stale, each with its last value (#53a188b). A new `Camera` at the same topic then writes
    into the copies the collections already hold: both read 0.8, report themselves alive, stay the
    very objects they were, and receive a later put (#7ac6839's shape, one level deeper: #cbc5049).
    Nothing reports a takeover. TypeScript matches, pinned in its links tests.
    """
    camera = Camera("robot/cam2", synq_authoritive=True, exposure=0.4)
    robot = Robot("robot/shelf2", synq_authoritive=True)
    robot.spares = [Link("host/robot/cam2")]
    robot.cameras = {"front": Link("host/robot/cam2")}
    mirror = Robot.from_topic("host/robot/shelf2", session=other)
    wait_for(lambda: getattr(mirror.spares[0], "exposure", None) == 0.4)
    wait_for(lambda: getattr(mirror.cameras["front"], "exposure", None) == 0.4)
    in_list = mirror.spares[0]
    in_map = mirror.cameras["front"]
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    camera.close()
    # Both entries go stale: a collection travels as one value, but each entry watches its own key.
    wait_for(lambda: not mirror.spares[0].synq_alive and not mirror.cameras["front"].synq_alive)
    assert (mirror.spares[0].exposure, mirror.cameras["front"].exposure) == (0.4, 0.4)

    fresh = Camera("robot/cam2", synq_authoritive=True, exposure=0.8)
    wait_for(lambda: mirror.spares[0].exposure == 0.8)  # the list entry follows the new owner
    wait_for(lambda: mirror.cameras["front"].exposure == 0.8)  # and so does the map key
    assert mirror.spares[0].synq_alive and mirror.cameras["front"].synq_alive
    assert mirror.spares[0] is in_list  # the copy the collection held, not a replacement
    assert mirror.cameras["front"] is in_map

    fresh.exposure = 1.2
    wait_for(lambda: mirror.spares[0].exposure == 1.2 and mirror.cameras["front"].exposure == 1.2)

    with pytest.raises(AssertionError):  # a takeover is not bad data: nothing to report
        wait_for(lambda: len(bad) > 0, 1.0)

    fresh.close()
    robot.close()
    mirror.close()


def test_a_collection_entry_reads_alive_again_when_another_type_takes_its_topic(other):
    """Sharp edge, recorded: each entry's `synq_alive` speaks for its key, not for what it copied.

    A list entry and a map key follow one topic; closing the owner leaves both stale at 0.4
    (#53a188b). When a `Tripod` takes that topic, liveliness returns for the key, so both entries
    read alive again while still holding the closed object's values, and neither has a `rebind`:
    only a placeholder gets one. Nothing is fetched, and nothing is reported. This pins today's
    semantics - #4f9dcbb decides whether a revival must be checked by type - and sits beside
    #3b70cbf, which records the same for a plain field. TypeScript reads the same way.
    """
    camera = Camera("robot/cam1", synq_authoritive=True, exposure=0.4)
    robot = Robot("robot/shelf1", synq_authoritive=True)
    robot.spares = [Link("host/robot/cam1")]
    robot.cameras = {"front": Link("host/robot/cam1")}
    mirror = Robot.from_topic("host/robot/shelf1", session=other)
    wait_for(lambda: getattr(mirror.spares[0], "exposure", None) == 0.4)
    wait_for(lambda: getattr(mirror.cameras["front"], "exposure", None) == 0.4)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    camera.close()
    wait_for(lambda: not mirror.spares[0].synq_alive and not mirror.cameras["front"].synq_alive)

    tripod = Tripod("robot/cam1", synq_authoritive=True, legs=4)
    # Each entry watches its own key, so one foreign holder revives both of them.
    wait_for(lambda: mirror.spares[0].synq_alive and mirror.cameras["front"].synq_alive)
    for entry in (mirror.spares[0], mirror.cameras["front"]):
        assert isinstance(entry, Camera), type(entry)
        assert entry.exposure == 0.4  # the values of an object that closed
        assert not hasattr(entry, "rebind")  # only a placeholder can be rebound

    with pytest.raises(AssertionError):  # nothing was fetched, so there is nothing to report
        wait_for(lambda: len(bad) > 0, 1.0)

    tripod.close()
    robot.close()
    mirror.close()


def test_a_mirror_that_writes_a_refused_link_never_hears_about_it(other, open_session):
    """The writer of a refused link keeps the `Link`; a mirror opened later is the one that is told.

    A mirror writes a link whose topic serves another type. The write reaches the owner and stays
    a link there, and neither side reports anything: following is what refuses, and nothing follows
    a field on the side that wrote it (#72530da). A third session opening a mirror of that owner
    gets an `ObjectNotFound` at `camera`, with a notice naming that path and both type ids.
    TypeScript shows the same placeholder but no notice, which #577833e records.
    """
    tripod = Tripod("robot/cam0", synq_authoritive=True, legs=3)
    robot = Robot("robot/shelf9", synq_authoritive=True)
    owner_bad: list[tuple[str, str]] = []
    robot.synq_signal_bad_data.connect(lambda path, reason: owner_bad.append((path, reason)))
    mirror = Robot.from_topic("host/robot/shelf9", session=other)
    writer_bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: writer_bad.append((path, reason)))

    mirror.camera = Link("host/robot/cam0")
    wait_for(lambda: isinstance(robot.camera, Link))  # the write reached the owner as a link
    assert robot.camera == Link("host/robot/cam0")
    with pytest.raises(AssertionError):  # nothing follows it here, so nothing refuses
        wait_for(lambda: not isinstance(mirror.camera, Link) or writer_bad or owner_bad, 1.0)
    assert mirror.camera == Link("host/robot/cam0")

    third = open_session()
    third_bad: list[tuple[str, str]] = []
    # Subscribe before delivery starts. The refusal can arrive before a
    # blocking from_topic returns, and signals do not replay past emissions.
    with third._lock:
        fresh = Robot.from_topic("host/robot/shelf9", session=third, wait=False)
        fresh.synq_signal_bad_data.connect(lambda path, reason: third_bad.append((path, reason)))
    wait_for(lambda: isinstance(fresh.camera, ObjectNotFound))  # a later mirror is the one told
    assert fresh.camera.topic == "host/robot/cam0"
    wait_for(lambda: len(third_bad) > 0)
    path, why = third_bad[0]
    assert path == "camera", third_bad
    assert "wrong type" in why, why
    serving = Tripod.synq_type_id.split(":")[0]  # what serves that topic
    wanted = Camera.synq_type_id.split(":")[0]  # what a `Camera` mirror asked for
    assert serving in why and wanted in why, why

    # `third` is left to the open_session fixture, which closes what it opened.
    fresh.close()
    mirror.close()
    robot.close()
    tripod.close()


def test_a_mirror_that_writes_a_good_link_keeps_the_link_itself(other, open_session):
    """A mirror that writes a valid link keeps that `Link`; another mirror is the one that follows.

    The write reaches the owner and is stored there as a link. Nothing on the writing side ever
    materializes it: the field is still that same `Link` after a quiet window, because following
    happens when a copy reads state (#1d8222c). A mirror opened later follows the field and reaches
    the target's state, which is why the guide says to open that topic yourself if you want the
    object where you wrote the link. TypeScript does the same, pinned in its links tests.
    """
    camera = Camera("robot/cam7", synq_authoritive=True, exposure=0.6)
    robot = Robot("robot/shelf7", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf7", session=other)

    mirror.camera = Link("host/robot/cam7")
    assert isinstance(mirror.camera, Link), type(mirror.camera)
    assert not isinstance(mirror.camera, ObjectNotFound)  # the target is right: nothing refused
    with pytest.raises(AssertionError):  # no follow is coming on the side that wrote it
        wait_for(lambda: not isinstance(mirror.camera, Link), 1.0)
    assert mirror.camera == Link("host/robot/cam7")

    wait_for(lambda: robot.camera == Link("host/robot/cam7"))  # the owner keeps it as a link too

    third = open_session()
    fresh = Robot.from_topic("host/robot/shelf7", session=third)
    # A mirror opened later does follow. Gate on the value, not the class (#53a188b's trap).
    wait_for(lambda: getattr(fresh.camera, "exposure", None) == 0.6)

    fresh.close()
    mirror.close()
    robot.close()
    camera.close()


def test_a_mirror_that_writes_an_entry_keeps_the_link_in_the_collection(other, open_session):
    """A written collection entry stays a `Link` in the copy that wrote it, as a plain field does.

    A mirror puts one link into `spares`. The entry is that same `Link` after a quiet window and
    carries no state: following happens when a copy reads state, and nothing reads state on the side
    that wrote (#1d8222c's shape one level deeper, #6880f97). The owner stores `[Link(...)]`, so the
    link is published as written. A mirror opened later follows the entry and reaches the target's
    state - gated on the value, never on the class (#53a188b's trap). TypeScript matches.
    """
    camera = Camera("robot/cam6", synq_authoritive=True, exposure=0.5)
    robot = Robot("robot/shelf6", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf6", session=other)

    mirror.spares = [Link("host/robot/cam6")]
    assert isinstance(mirror.spares[0], Link), type(mirror.spares[0])
    with pytest.raises(AssertionError):  # no follow is coming on the side that wrote it
        wait_for(lambda: getattr(mirror.spares[0], "exposure", None) is not None, 1.0)
    assert mirror.spares == [Link("host/robot/cam6")]

    wait_for(lambda: robot.spares == [Link("host/robot/cam6")])  # published as a link, as written

    third = open_session()
    fresh = Robot.from_topic("host/robot/shelf6", session=third)
    # A mirror opened later does follow this entry, and fetches its state.
    wait_for(lambda: len(fresh.spares) == 1 and getattr(fresh.spares[0], "exposure", None) == 0.5)

    fresh.close()
    mirror.close()
    robot.close()
    camera.close()


def test_a_mirror_that_writes_an_object_keeps_that_object(other, open_session):
    """A mirror that writes an object keeps that very object in its own field, and it stays live.

    A link written by a mirror stays an inert `Link` (#1d8222c). An object is different: the copy
    you handed over keeps working, so a further put from wherever that object is owned reaches the
    entry you wrote (#8f8fdcd). It works for a mirror of an object owned elsewhere and for one
    owned here, in a list and in a map. On the wire every one of them is still a link, so a mirror
    opened later follows the entry too. TypeScript matches, pinned in its links tests.
    """
    camera = Camera("robot/cam2d", synq_authoritive=True, exposure=0.2)
    robot = Robot("robot/shelf2d", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf2d", session=other)

    held = Camera.from_topic("host/robot/cam2d", session=other)  # a mirror, placed into a list
    wait_for(lambda: getattr(held, "exposure", None) == 0.2)
    mirror.spares = [held]
    assert mirror.spares[0] is held  # the entry is that object, not a link standing in for it
    assert mirror.spares[0].exposure == 0.2
    wait_for(lambda: robot.spares == [Link("host/robot/cam2d")])  # published as a link, as always

    camera.exposure = 0.45  # the owner of that object puts again
    wait_for(lambda: mirror.spares[0].exposure == 0.45)  # and the entry you wrote follows it

    with other.as_default():  # an object owned where the mirror lives, placed into a map
        built = Camera("robot/newcam2d", synq_authoritive=True, exposure=1.25)
    mirror.cameras = {"new": built}
    assert mirror.cameras["new"] is built
    # Name the topic by its end: the base topic belongs to the session that owns the object.
    wait_for(lambda: isinstance(robot.cameras.get("new"), Link))
    assert robot.cameras["new"].topic.endswith("robot/newcam2d"), robot.cameras

    built.exposure = 1.5
    wait_for(lambda: mirror.cameras["new"].exposure == 1.5)

    third = open_session()
    fresh = Robot.from_topic("host/robot/shelf2d", session=third)
    # A later mirror follows both entries and reaches their state (#53a188b's value gate).
    wait_for(
        lambda: (
            getattr(fresh.spares[0], "exposure", None) == 0.45
            and getattr(fresh.cameras["new"], "exposure", None) == 1.5
        )
    )

    fresh.close()
    held.close()
    built.close()
    mirror.close()
    robot.close()
    camera.close()


def test_an_object_closed_here_keeps_its_values_and_its_reports(other):
    """An object this session closes still reads its last values: only the serving stops.

    A copy a mirror placed in a collection keeps its values when that topic's owner goes away,
    and says nobody answers - #53a188b seen through a written entry (#23f01b4). Closing that copy
    here leaves its fields readable, and the copy then says nobody answers: the handle is gone, so
    nothing reaches the topic through it (#13d5bd1). `synq_has_listeners()` on a closed object stays
    unpinned: it fails differently per binding. An object owned here reports `synq_alive` true, and
    keeps doing so after this session closed it - that answer speaks for the topic.
    """
    camera = Camera("robot/cam5f", synq_authoritive=True, exposure=0.2)
    robot = Robot("robot/shelf5f", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf5f", session=other)
    held = Camera.from_topic("host/robot/cam5f", session=other)
    wait_for(lambda: getattr(held, "exposure", None) == 0.2)
    mirror.spares = [held]

    camera.close()  # whoever serves that topic goes away
    wait_for(lambda: not mirror.spares[0].synq_alive)  # the entry says nobody answers
    assert mirror.spares[0] is held  # still the object that was placed, not a placeholder
    assert mirror.spares[0].exposure == 0.2  # its values stay, as for a followed field

    held.close()  # this session closes the copy it placed
    assert mirror.spares[0].exposure == 0.2  # closing stops serving, not reading
    assert not mirror.spares[0].synq_alive  # a copy closed here answers for nothing (#13d5bd1)

    owned_here = Camera("robot/cam6f", synq_authoritive=True, exposure=0.8)
    assert owned_here.synq_alive  # an owner answers for itself...
    owned_here.close()
    assert owned_here.synq_alive  # ...and keeps saying so after a close here (#23f01b4)

    mirror.close()
    robot.close()


def test_a_refusal_at_open_is_answerable_by_rebinding(other, open_session):
    """A link refused while a mirror opens leaves a placeholder that says why when asked.

    The owner's state already holds the bad link, so the refusal happens before any listener
    can exist - in TypeScript no listener could exist yet (#577833e). Asking answers it:
    `rebind()` on the placeholder tries the fetch again, and its failure names the type the topic
    serves and the type the field wants. That is how a reader learns why a field holds a
    placeholder when the notice went nowhere observable. The TypeScript test asserts the same
    message, plus the structured reason it carries there.
    """
    tripod = Tripod("robot/cam0z", synq_authoritive=True)  # the wrong type for this field
    robot = Robot("robot/shelf0z", synq_authoritive=True)
    robot.camera = Link("host/robot/cam0z")

    third = open_session()
    fresh = Robot.from_topic("host/robot/shelf0z", session=third)
    wait_for(lambda: isinstance(fresh.camera, ObjectNotFound), 8.0)
    assert fresh.camera.topic == "host/robot/cam0z"

    with pytest.raises(TimeoutError) as caught:
        fresh.camera.rebind(timeout=3.0)
    # The reason is the same one a bad-data notice would carry (#388893e's wording).
    assert "wrong type" in str(caught.value), caught.value
    assert "host/robot/cam0z" in str(caught.value), caught.value

    fresh.close()
    robot.close()
    tripod.close()


def test_a_mirror_that_writes_a_link_into_a_map_keeps_the_link(other, open_session):
    """A written map entry stays a `Link` in the copy that wrote it, as a list entry does.

    #6880f97 pinned this shape for a list, and TypeScript pins both forms; Python's map case was
    measured but never committed (#0ef7094). The entry carries no state on the writing side, the
    owner keeps the map as written, and a mirror opened later follows the entry and reaches its
    values - gated on the value, not the class (#53a188b's trap). No production change: the two
    bindings already agree.
    """
    camera = Camera("robot/cam3g", synq_authoritive=True, exposure=0.2)
    robot = Robot("robot/shelf3g", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf3g", session=other)

    mirror.cameras = {"front": Link("host/robot/cam3g")}
    entry = mirror.cameras["front"]
    assert isinstance(entry, Link), type(entry)
    with pytest.raises(AssertionError):  # no follow is coming on the side that wrote it
        wait_for(lambda: getattr(mirror.cameras["front"], "exposure", None) is not None, 1.0)
    assert mirror.cameras == {"front": Link("host/robot/cam3g")}

    wait_for(lambda: robot.cameras == {"front": Link("host/robot/cam3g")})  # stored as written

    third = open_session()
    fresh = Robot.from_topic("host/robot/shelf3g", session=third)
    # A mirror opened later follows this entry, and reaches its state.
    wait_for(lambda: getattr(fresh.cameras.get("front"), "exposure", None) == 0.2)

    fresh.close()
    mirror.close()
    robot.close()
    camera.close()


def test_two_entries_of_one_map_naming_one_topic_share_their_placeholder(other):
    """Two links to one topic in one map: both keys get a placeholder, one rebind fills both.

    #adfde90 pinned this shape for a list and #cddf760 for two separate fields; the map form is
    what a keyed registry writes (#4b5bf4a). A field is fetched once per topic it names, so both
    keys share one placeholder, and filling it replaces every occurrence inside that field's value.
    The TypeScript test pins the same shape against an object owned in TypeScript.
    """
    robot = Robot("robot/shelf9m", synq_authoritive=True)
    mirror = Robot.from_topic("host/robot/shelf9m", session=other)
    bad: list[tuple[str, str]] = []
    mirror.synq_signal_bad_data.connect(lambda path, reason: bad.append((path, reason)))

    robot.cameras = {"front": Link("host/robot/gone9m"), "rear": Link("host/robot/gone9m")}
    wait_for(
        lambda: (
            len(mirror.cameras) == 2 and isinstance(mirror.cameras.get("front"), ObjectNotFound)
        ),
    )
    wait_for(lambda: isinstance(mirror.cameras.get("rear"), ObjectNotFound))
    assert (
        mirror.cameras["front"] is mirror.cameras["rear"]
    )  # one fetch per topic, so one placeholder

    camera = Camera("robot/gone9m", synq_authoritive=True, exposure=0.7)
    found = mirror.cameras["front"].rebind()
    assert found.exposure == 0.7
    wait_for(lambda: isinstance(mirror.cameras.get("front"), Camera))
    assert mirror.cameras["rear"] is found  # rebinding one key filled the other

    assert bad == [], bad  # nobody served it, which is not bad incoming data
    camera.close()
    robot.close()


def test_rebinding_two_fields_that_name_one_topic_gives_one_mirror(other):
    """Rebinding a second field reuses the mirror the first rebind fetched (#6833514).

    Two fields name one topic nobody serves, so each holds a placeholder of its own (#cddf760). An
    owner starts, and rebinding the first field brings a live mirror. Rebinding the second opens no
    second copy: one topic gives a copy one mirror, however many fields name it - what the guide
    says for state that arrives (#dc046ec), and what TypeScript already did.
    """
    robot = Robot("robot/shelf8c", synq_authoritive=True)
    robot.camera = Link("host/robot/cam8c")
    robot.spares = [Link("host/robot/cam8c")]
    mirror = Robot.from_topic("host/robot/shelf8c", session=other)
    wait_for(
        lambda: (
            isinstance(mirror.camera, ObjectNotFound)
            and isinstance(mirror.spares[0], ObjectNotFound)
        )
    )

    camera = Camera("robot/cam8c", synq_authoritive=True, exposure=0.9)
    first = mirror.camera.rebind(timeout=3.0)
    assert first.exposure == 0.9
    second = mirror.spares[0].rebind(timeout=3.0)
    assert second is first, "the second rebind opened another copy of one topic"
    assert mirror.spares[0] is first

    camera.exposure = 0.95
    wait_for(lambda: mirror.camera.exposure == 0.95)
    assert mirror.spares[0].exposure == 0.95  # one subscription, read through both places

    camera.close()
    robot.close()
    mirror.close()
    mirror.close()
