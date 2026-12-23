# Nested objects and links

A field can hold another syncable object:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from dataclasses import dataclass, field

from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Camera(SyncableObject):
    exposure: float = 0.01


@dataclass
class Robot(SyncableObject):
    camera: Camera | None = None
```
:::

:::{tab-item} TypeScript
:sync: typescript

`t.link(Type)` declares a field that holds an object of that type:

```ts
import { synq, t } from "spirisynq";

export const Camera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .fields({ exposure: t.float().default(0.01) });

export const Robot = synq
  .type("Robot", { id: "c4a7e2f1-8b3d-4c6e-9a1f-5d2b7e0c4a96:1" })
  .fields({ camera: t.link(Camera).optional() });
```
:::
::::

Each syncable object is published once, at its own topic. The parent doesn't copy the child's
state: on the wire, the parent's field is a *link*, the child's topic:

```yaml
camera: !Link myhost/robot/camera
```

The parent's schema says only that `camera` is a link to a `Camera`. The child's fields are in
the child's own schema, and a mirror fetches the child's state from the child's owner.

## Assigning a child

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
robot = Robot("./robot", synq_authoritive=True)
robot.camera = Camera("./robot/camera", synq_authoritive=True)
robot.camera.exposure = 0.02   # published on myhost/robot/camera/exposure
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
const robot = await Robot.own("./robot");
robot.camera = await Camera.own("./robot/camera");
robot.camera.exposure = 0.02;   // published on myhost/robot/camera/exposure
```
:::
::::

By default a child's topic is its parent's topic followed by the field name:
`myhost/robot/camera`. A link can point anywhere, though; the child doesn't have to live under
its parent.

:::{note}
Children don't yet get their default topic automatically. Give each child its topic when you
create it, as above.
:::

## Objects, mirrors and links are interchangeable

A field holding a syncable object accepts any of:

- an authoritative object;
- a mirror of an object owned elsewhere;
- a link to a topic.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from SpiriSynq.link import Link

robot.camera = Camera("./robot/camera", synq_authoritive=True)  # owned here
robot.camera = Camera.from_topic("otherhost/camera")             # owned elsewhere
robot.camera = Link("otherhost/camera")                          # just the topic
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
import { Link } from "spirisynq";

robot.camera = await Camera.own("./robot/camera");       // owned here
robot.camera = await Camera.mirror("otherhost/camera");  // owned elsewhere
robot.camera = new Link("otherhost/camera");             // just the topic
```
:::
::::

All three are published the same way, as a link to the object's topic.

A mirror accepts these writes too, and its own field then keeps the link you gave it. Following
happens when a copy reads state, not where a write starts. To work with the target in the process
that wrote the link, open a copy of that topic there.

An object you write is different: your own copy keeps the object itself, and it goes on following
every change to it. A link stays a link. So hand a field an object when you want to keep using it
where you wrote it, and a link when you only want to name the topic.

## Reassigning and closing

Assigning a new value to the field replaces the old one. The field no longer holds the old
object, but it isn't closed by that.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

If nothing else refers to the old object, Python garbage-collects it, which closes it.
:::

:::{tab-item} TypeScript
:sync: typescript

The old object stays open until you close it. Close it if nothing else uses it:

```ts
const old = robot.camera;
robot.camera = await Camera.own("./robot/camera2");
await old?.synq.close();
```
:::
::::

Children outlive their parents. Closing `robot` leaves `robot.camera` open, and its owner keeps
serving it.

Closing an object stops its serving, not its reading: its fields still hold their last values. A copy you
closed here then reports that nobody answers for it - the handle is gone, so ask a fresh copy whether the
topic has an owner. An object owned here goes on reporting that someone answers for it: that answer speaks
for the topic, not for whether this session still holds the object open. Asking whether anything listens to
a closed object fails, differently in each binding today.

## Mirrors follow links

When you mirror the parent, the mirror follows its links by default: `mirror.camera` is a mirror
of the camera, so you can reach through the tree. When the link changes on the owner, the mirror
switches to mirroring the new target.

Following can be turned off. The mirror's link fields then hold links, which you can resolve
yourself.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
robot = Robot.from_topic("myhost/robot")
print(robot.camera.exposure)
```

To turn following off, pass `follow_links=False`. The link fields then hold `Link`s:

```python
robot = Robot.from_topic("myhost/robot", follow_links=False)
camera = robot.camera.resolve(Camera)
```
:::

:::{tab-item} TypeScript
:sync: typescript

`Robot.mirror` resolves once the links it follows are mirrored too:

```ts
const robot = await Robot.mirror("myhost/robot");
if (robot.camera && !(robot.camera instanceof Link)) {
  console.log(robot.camera.exposure);
}
```

A link field can also hold a `Link`, which you can set it to, so check before reading the
target's fields.

When the link changes, the field holds the new mirror as soon as it has its state; until then it
holds the old one.

To turn following off, pass `{ followLinks: false }`. The link fields then hold `Link`s:

```ts
const robot = await Robot.mirror("myhost/robot", { followLinks: false });
const camera = await robot.camera?.resolve(Camera);
```
:::
::::

## Collections of children

A list or map of syncable objects is a collection of links:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
@dataclass
class Fleet(SyncableObject):
    robots: dict[str, Robot] = field(default_factory=dict)
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
export const Fleet = synq
  .type("Fleet", { id: "7b9d1f3a-5c2e-4a8b-9d6f-1e3a5c7b9d24:1" })
  .fields({ robots: t.map(t.link(Robot)) });
```
:::
::::

On the wire, `robots` is a mapping from names to links. A mirror of the fleet follows each link.

Writing an entry from a mirror behaves the same way as writing one field: that copy keeps the link
you gave it, and only a mirror opened afterward follows it.

## When a link can't be followed

- **The target has the wrong type.** A link to something that isn't a `Camera` in a
  `Camera` field is bad incoming data, handled like any other (see
  [Bad incoming data](objects.md#bad-incoming-data)). The state fetch names the type it wants, so an
  owner of another type refuses it and sends no values at all: the bad-data notice arrives on the
  object that holds the link, at the field's path, and the field then holds a not-found placeholder
  like the one below.
- **Nobody serves the topic.** The field holds a not-found placeholder, which carries the link's
  topic. It isn't retried on its own. Rebind it to try again, for example once the owner has
  started; on success the field holds a mirror.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The placeholder is an `ObjectNotFound`:

```python
from SpiriSynq.link import ObjectNotFound

if isinstance(robot.camera, ObjectNotFound):
    robot.camera.rebind()
```
:::

:::{tab-item} TypeScript
:sync: typescript

The placeholder is an `ObjectNotFound`, so a followed link field's type includes it:

```ts
import { ObjectNotFound } from "spirisynq";

if (robot.camera instanceof ObjectNotFound) {
  await robot.camera.rebind();
}
```
:::
::::

A bad-data notice reaches whoever was already listening. A refusal that happened while a copy was
opening may reach nobody: the link is followed before the copy can take a listener. Ask instead.
Rebinding tries the fetch again, and the failure gives the same reason - it names the type the topic
serves and the type the field wants.

Two fields can name one topic, and one list or map can hold two links to it. When the state arrives,
every place naming that topic holds the same mirror: three fields pointing at one camera give a copy of
`Robot` one mirror of that camera, not three. A refusal is different. Each field gets a placeholder of
its own, while two entries inside one field share theirs. One failure is therefore bad data at every
field path that holds such a link, not only at the first, and each notice names that field. Rebinding
fills the field that asked, every entry of that field at once: rebind each field you want filled. A field
rebound to a topic that another field of the same copy already mirrors takes that mirror, so the copy holds
one mirror of the topic rather than two.

A link that was followed, and whose target then goes away, is a different case. The field keeps the
mirror and the values it last had, and the copy reports that nobody answers for that object any more.
Nothing fetches the state again for you: ask the mirror whether its owner is still there before you
read past it.

What that question answers is about the topic, not about your copy. `alive` (`synq_alive` in Python,
`synq.alive` in TypeScript) says that something holds the key. An object of another type can take a topic
you kept a copy of, and `alive` comes back while the values stay those of the object that closed. A live
copy has no `rebind`: only a placeholder does. To reach whatever is at the topic now, ask for it - open a
mirror or resolve the link again. The fetch names the type it wants, so an object of another type refuses
and says so.
