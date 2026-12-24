# Objects and fields

## Defining an object

A syncable type is a set of named, typed fields, plus methods and settings. Every instance of it,
in every process, has the same fields:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

A syncable type is a dataclass that inherits from `SyncableObject`:

```python
from dataclasses import dataclass, field

from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Battery(SyncableObject):
    voltage: float = 0.0
    charging: bool = False
    cells: list[float] = field(default_factory=list)
```

The first argument to the constructor is the topic. `synq_authoritive=True` makes this process
the owner:

```python
battery = Battery("./battery", synq_authoritive=True, voltage=12.4)
```

Elsewhere, `Battery.from_topic("myhost/battery")` makes a mirror, waiting for the owner's state.
In async code, `await Battery.from_topic.as_async("myhost/battery")` does the same without
blocking the event loop.

SpiriSynq builds the type's schema from the class's fields and type annotations.
:::

:::{tab-item} TypeScript
:sync: typescript

A syncable type is declared with `synq.type`, and its fields with `.fields`:

```ts
import { synq, t } from "spirisynq";

export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    voltage: t.float(),
    charging: t.bool(),
    cells: t.list(t.float()),
  });

export type Battery = synq.Instance<typeof Battery>;
```

`Battery.own(topic, values)` makes this process the owner, with any fields you give it set:

```ts
const battery = await Battery.own("./battery", { voltage: 12.4 });
```

Elsewhere, `await Battery.mirror("myhost/battery")` makes a mirror.

SpiriSynq builds the type's schema from the `t` descriptions, and TypeScript infers the
object's type from them: `battery.voltage` is a `number`.

| `t` | TypeScript | Default |
| --- | --- | --- |
| `t.int()` | `number`; an integer outside ±2⁵³ is bad data | `0` |
| `t.int64()` | `bigint`, any 64-bit integer | `0n` |
| `t.float()` | `number` | `0` |
| `t.bool()` | `boolean` | `false` |
| `t.str()` | `string` | `""` |
| `t.bytes()` | `Uint8Array` | empty |
| `t.list(x)` | `x[]` | `[]` |
| `t.map(x)` | `Record<string, x>` | `{}` |
| `t.set(x)` | `Set<x>` | empty |
| `t.link(Type)` | the object; see [Nested objects and links](nested_objects.md) | |
| a struct | an object; see [How fields sync](#how-fields-sync) | its fields' defaults |

`.default(value)` gives a field another default, and `.optional()` lets it be `null`, its
default then. Field names are the type's names on the wire, the same in every language, so a
type shared with Python usually has snake_case names. The name `synq` is SpiriSynq's own, on
every object, and can't be a field's.
:::
::::

Each type has a JSON Schema. That schema, not the code that declared the type, is what the core
and other processes see, so a type declared in one language can be mirrored from any other. See
[Type identity and schemas](../type_identity.md).

## Topics

A topic is a slash-separated Zenoh key, such as `myhost/battery`. An authoritative object's topic
is placed under this machine's *base topic*, which comes from, in order:

1. the `SPIRI_SYNQ_BASE_TOPIC` environment variable;
1. the contents of `/etc/spirisynq_base_topic`;
1. the hostname.

A topic starting with `./` is relative to the base topic of the process that uses it, so on
`myhost`, `./battery` and `myhost/battery` name the same object. To name another machine's
object, write its topic in full.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`obj.synq_absolute_path` is the topic an object actually uses.
:::

:::{tab-item} TypeScript
:sync: typescript

A browser has no environment, files or hostname: its base topic is the `baseTopic` given to
`synq.open`. Without one, a topic starting with `./` is an error. Give each page that owns
objects a base topic of its own, so two open pages don't own the same topic.

`obj.synq.topic` is the topic an object actually uses.
:::
::::

In a container, the hostname belongs to the container. Bind-mount the machine's `/etc/hostname`
to `/etc/spirisynq_base_topic` so every container on the machine shares its base topic.

## Authoritative objects and mirrors

There is one authoritative instance of an object, its *owner*. It:

- answers remote method calls;
- serves the object's full state to mirrors when they start;
- serves the object's metadata and schema, for discovery;
- announces that the object is alive (see [Liveliness](liveliness.md)).

A mirror:

- fetches the full state from the owner when it starts, then follows changes;
- forwards remote method calls to the owner;
- can write fields, which every other process applies (see below).

SpiriSynq doesn't stop you running two authoritative instances on one topic, but the result is
undefined.

## How fields sync

Each field is published on its own key, `<topic>/<field>`. Assigning a field publishes the new
value; the change reaches every mirror and the owner.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
battery.voltage = 12.1   # published on myhost/battery/voltage
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
battery.voltage = 12.1;   // published on myhost/battery/voltage
```
:::
::::

A field whose type is a nested structure, not another syncable object, is synced field by field,
so setting `robot.gps.latitude` publishes on `<topic>/gps/latitude` alone. A structure that can't
be changed in place is published whole each time the field is assigned.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The nested structure is a dataclass. For it to sync field by field, it must emit change events:
inherit from `SubSyncableDataclass`. A frozen dataclass is published whole.
:::

:::{tab-item} TypeScript
:sync: typescript

The nested structure is a *struct*, declared like a type, with `synq.struct`. A struct's values
are plain objects, which SpiriSynq watches, so setting one of their fields is published on its
own. `.frozen()` makes a struct's values read-only, published whole:

```ts
export const Gps = synq
  .struct("Gps", { id: "9d2e4c1a-6b3f-4e8d-a5c7-1f0b2d4e6a83:1" })
  .fields({ latitude: t.float(), longitude: t.float() });

export const Robot = synq
  .type("Robot", { id: "c4a7e2f1-8b3d-4c6e-9a1f-5d2b7e0c4a96:1" })
  .fields({ gps: Gps });
```

```ts
robot.gps.latitude = 45.0;   // published on <topic>/gps/latitude
```
:::
::::

Containers, lists, maps and sets, are published whole whenever they change, whether they are
assigned or changed in place. Prefer them for small collections; a large or fast-changing
collection is better as separate fields, or encoded your own way (see
[Custom encoding](#custom-encoding)).

A field that holds another syncable object is a link. See
[Nested objects and links](nested_objects.md).

### Subscriptions are exact

An object subscribes only to the keys its type defines. A mirror subscribes to every key in its
type's schema, and nothing else. A key that isn't in the schema is never delivered to the object.

### Writes from mirrors

Any process can set a field: it puts the value on the field's key, and every process following
that field takes it, the owner included. To make a field read-only from the network, turn off
incoming writes for it on the authoritative object. The other processes then ignore writes to that
field, and the owner's value is the only one.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
@dataclass
class Battery(SyncableObject):
    voltage: float = 0.0
    voltage_ignore_incoming = True
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.fields({
  voltage: t.float().ignoreIncoming(),
})
```
:::
::::

This is a field setting; see [Field settings](#field-settings).

### Fields that aren't synced

A type can have fields that are never published or received, for state that stays in one
process. It can also have fields that are synced as they change but left out of the full state a
new mirror fetches: use that for large values, such as raw images, that a new mirror can wait for.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Fields in `synq_skip_sync` are never published or received:

```python
@dataclass
class Camera(SyncableObject):
    synq_skip_sync = SyncableObject.synq_skip_sync | {"local_cache"}
    exposure: float = 0.01
    local_cache: dict = field(default_factory=dict)
```

Fields in `synq_skip_rehydrate` are synced as they change, but left out of the full state.
:::

:::{tab-item} TypeScript
:sync: typescript

`.skipSync()` makes a field that is never published or received, and `.skipRehydrate()` one
that is left out of the full state:

```ts
.fields({
  exposure: t.float().default(0.01),
  local_cache: t.map(t.str()).skipSync(),
  raw: t.bytes().skipRehydrate(),
})
```
:::
::::

### Publishing only when someone is listening

An owner can skip publishing a field when no other process is subscribed to it. This only works
for fields with incoming writes turned off: an owner that accepts writes on a field is itself
subscribed to it, and Zenoh counts that subscription as a listener.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
@dataclass
class Camera(SyncableObject):
    image: bytes = b""
    image_ignore_incoming = True
    image_lazy = True
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.fields({
  image: t.bytes().ignoreIncoming().lazy(),
})
```
:::
::::

A lazy field is still sent to new mirrors as part of the object's full state.

### Streams: On-demand fields

Some fields are streams, not state: a camera's frames, a lidar's scans. Most mirrors don't want
them, and the owner shouldn't spend time making them when nobody does. Make such a field *on
demand*:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
@dataclass
class Jpeg(SubSyncableDataclass):
    quality: int = 80
    data: bytes = b""
    data_on_demand = True
    data_qos = qos.background

    def data_before_send(self, data: bytes, sample: Sample) -> None:
        sample.send(data, encoding="image/jpeg")

    def data_after_receive(self, sample: Sample) -> bytes:
        return sample.payload


@dataclass
class Camera(SyncableObject):
    jpeg: Jpeg = field(default_factory=Jpeg)
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
import { qos, synq, t } from "spirisynq";

export const Jpeg = synq
  .struct("Jpeg", { id: "5e8b1d3f-2a7c-4f9e-8b6d-0c3a5e7f9b12:1" })
  .fields({
    quality: t.int().default(80),
    data: t.bytes().onDemand().qos(qos.background),
  })
  .hooks("data", {
    beforeSend(self, data, sample) {
      sample.send(data, { encoding: "image/jpeg" });
    },
    afterReceive(self, sample) {
      return sample.payload;
    },
  });

export const Camera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .fields({ jpeg: Jpeg });
```
:::
::::

An on-demand field's key starts with `@`: `<topic>/jpeg/@data`. A zenoh wildcard never matches a
chunk starting with `@`, so nothing receives the field without asking for it by name:

- A mirror doesn't receive it until it subscribes, and the state a new mirror fetches leaves it
  out. Subscribing fetches the field's last value; unsubscribing lets go. Subscriptions are
  counted, so each part of a program can hold its own. A field left out of the full state isn't
  fetched on subscribing: useful for a video's frames between keyframes, which mean nothing alone.
- The owner publishes it only while someone is subscribed, and ignores writes to it from
  mirrors. It can ask whether anyone is listening, and get a signal when that changes, to know
  when to start or stop producing.
- It isn't part of the value of the structure holding it: assigning `camera.jpeg` whole sends
  `quality`, not the frame.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`mirror.synq_subscribe("jpeg/data")` subscribes and `mirror.synq_unsubscribe("jpeg/data")` lets
go. On the owner, `camera.synq_has_listeners("jpeg/data")` says whether anyone is listening, and
`synq_signal_listeners` fires when that changes.
:::

:::{tab-item} TypeScript
:sync: typescript

`await mirror.synq.subscribe("jpeg/data")` subscribes, and returns a function that lets go. On
the owner, `camera.synq.hasListeners("jpeg/data")` says whether anyone is listening, and
`camera.synq.onListeners((path, listening) => ...)` is called when that changes.
:::
::::

The `@` is part of the type's schema, so mirrors in every language treat the field the same way.

## Field settings

A field's settings say how this process handles it. They are fixed when the type is declared and
can't be changed at run time, but a field with a [`before_send`](#custom-encoding) can send any
one value with other QoS: see [QoS for one value](#qos-for-one-value). They are never synced as
values, but they are part of the type's schema, so a type built from the schema in another project
handles each field as the declaring project does.

| Setting | Values | Default |
| --- | --- | --- |
| QoS | A priority preset, below. | `data` |
| Reliability | `drop` or `reliable`, below. | `drop` |
| Ignore incoming | Ignore writes from other processes. Owner only. | Off |
| Lazy | Publish only when someone is listening. Owner only. | Off |
| On demand | A stream: see [Streams](#streams-on-demand-fields). Part of the type. | Off |

A setting goes on the type that declares the field. For a field of a nested structure, put it on
the nested type.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

A setting for a field is a class attribute named after the field, `<field>_<setting>`:
`<field>_qos`, `<field>_reliability`, `<field>_ignore_incoming`, `<field>_lazy` and
`<field>_on_demand`. The presets are in `SpiriSynq.qos`; the others take `True`:

```python
from dataclasses import dataclass

from SpiriSynq import qos
from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Camera(SyncableObject):
    exposure: float = 0.01
    exposure_qos = qos.realtime

    image: bytes = b""
    image_qos = qos.background

    recording: bool = False
    recording_reliability = qos.reliable
```

Settings have no type annotation, so the dataclass doesn't make them fields.
:::

:::{tab-item} TypeScript
:sync: typescript

A setting is a method on the field's `t` description: `.qos(...)`, `.reliability(...)`,
`.ignoreIncoming()`, `.lazy()` and `.onDemand()`. The presets are in `qos`:

```ts
import { qos, synq, t } from "spirisynq";

export const Camera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .fields({
    exposure: t.float().default(0.01).qos(qos.realtime),
    image: t.bytes().qos(qos.background),
    recording: t.bool().reliability(qos.reliable),
  });
```
:::
::::

### Priority

From highest to lowest:

| Preset | Use it for |
| --- | --- |
| `realtime` | Control loops and anything that must not wait. |
| `interactive_high` | Values a person is waiting on. |
| `interactive_low` | |
| `data_high` | |
| `data` | The default. |
| `data_low` | |
| `background` | Bulk data, such as images and logs. |

### Reliability

| Preset | Behaviour |
| --- | --- |
| `drop` | Best effort: a value lost in transit stays lost. The default. |
| `reliable` | A value lost in transit is sent again. |

Most fields are values that are replaced often, such as sensor readings, positions or video
frames. For those, a lost value is soon replaced by a newer one, and resending a stale value would
only get in the way.

Use `reliable` for a field where every change matters, and that might not change again soon:
a mode, a setting, a flag such as `recording` above. If a change to `recording` were lost, mirrors
would show the old value until the next change, however long that takes.

A new mirror always gets the current value of every field, in the full state it fetches when it
starts, whatever the field's reliability.

## Custom encoding

Values go on the wire as YAML. YAML is readable and works for every type, but it's a poor fit for
some data. An image in YAML is a base64 string, a third bigger than the image itself, and the
camera has already compressed it once.

For a field like that, give it two hooks, and handle the encoding yourself:

- **`before_send`** runs in the process that publishes a new value: the owner when the field
  changes, or a mirror when it writes the field. It gets the value and a *sample*, and sends it,
  exactly once, either raw, as a payload with an encoding and an optional attachment, or encoded
  the usual way.
- **`after_receive`** runs in each process that receives a value: the mirrors, and the owner
  when a mirror writes the field. It gets the sample, with its payload (bytes), encoding and
  attachment, and returns the field's value. It can also decode the sample the usual way.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The hooks are methods named after the field, `<field>_before_send` and `<field>_after_receive`,
alongside its settings:

```python
@dataclass
class Camera(SyncableObject):
    image: Image | None = None
    image_qos = qos.background

    def image_before_send(self, image: Image, sample: Sample) -> None:
        sample.send(image.to_jpeg(quality=80), encoding="image/jpeg")

    def image_after_receive(self, sample: Sample) -> Image:
        return Image.from_jpeg(sample.payload)
```

`before_send` sends raw with `sample.send(payload, encoding=..., attachment=...)`, or the usual
way with `sample.send_value(value)`. In `after_receive`, the sample has `payload`, `encoding` and
`attachment`, and `sample.decode()` decodes it the usual way.
:::

:::{tab-item} TypeScript
:sync: typescript

The hooks are `beforeSend` and `afterReceive`, given with `.hooks(field, ...)` after the fields:

```ts
export const Camera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .fields({
    image: Image.optional().qos(qos.background),
  })
  .hooks("image", {
    beforeSend(self, image, sample) {
      sample.send(toJpeg(image, 80), { encoding: "image/jpeg" });
    },
    afterReceive(self, sample) {
      return fromJpeg(sample.payload);
    },
  });
```

`beforeSend` sends raw with `sample.send(payload, { encoding, attachment })`, or the usual way
with `sample.sendValue(value)`. In `afterReceive`, the sample has `payload`, `encoding` and
`attachment`, and `sample.decode()` decodes it the usual way. Both run synchronously.
:::
::::

Each is optional, and works on its own. They are the field's counterpart of a remote method's
[`before_call` and `after_call`](remote_methods.md#hooks-on-the-caller).

The full state a new mirror fetches carries each field as its `before_send` sent it, and goes
through `after_receive` like any other value.

Uses:

- **Images and video frames**: JPEG or PNG, or raw pixels with a small header.
- **Compression**: a large text field, such as a log or a map, compressed with zstd.
- **Packed numbers**: a list of floats as binary, a fraction of its size as text.

To share an encoding between fields, write it once as a function and call it from each field's
hooks.

### QoS for one value

Sending a sample can override the field's QoS and reliability, for this value alone. Video is the
usual case: a frame between keyframes can drop, since the next one soon replaces it, but a lost
keyframe spoils every frame until the next one.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`sample.send` and `sample.send_value` take `qos=` and `reliability=`:

```python
@dataclass
class Camera(SyncableObject):
    frame: Frame | None = None
    frame_qos = qos.background

    def frame_before_send(self, frame: Frame, sample: Sample) -> None:
        if frame.keyframe:
            sample.send(frame.data, encoding="video/h264", reliability=qos.reliable)
        else:
            sample.send(frame.data, encoding="video/h264")
```
:::

:::{tab-item} TypeScript
:sync: typescript

`sample.send` and `sample.sendValue` take `qos` and `reliability` in their options:

```ts
.fields({
  frame: Frame.optional().qos(qos.background),
})
.hooks("frame", {
  beforeSend(self, frame, sample) {
    if (frame.keyframe) {
      sample.send(frame.data, { encoding: "video/h264", reliability: qos.reliable });
    } else {
      sample.send(frame.data, { encoding: "video/h264" });
    }
  },
})
```
:::
::::

A setting left out stays the field's. The values are the presets of the field settings. A
`before_send` written in WASM (see [WASM](wasm.md)) sends with the field's settings.

## Reacting to changes

See [Reacting to changes](callbacks.md): callbacks declared on the type, and signals your own
program connects to.

## Bad incoming data

An incoming value that can't be applied is dropped, and the object emits a signal so you can log
it or recover. A value is bad when:

- it isn't YAML, and the field has no `after_receive` to decode it;
- it decodes, or its `after_receive` returns, the wrong type for the field;
- it is a link to an object of the wrong type (see
  [Nested objects and links](nested_objects.md)).

The core checks only routing. Decoding the value and checking it against the field's type is
done by the language binding.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
def on_bad_data(path: str, reason: str) -> None:
    print(f"dropped a value for {path}: {reason}")

mirror.synq_signal_bad_data.connect(on_bad_data)
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
mirror.synq.onBadData((path, reason) => {
  console.warn(`dropped a value for ${path}: ${reason}`);
});
```
:::
::::

## Escape hatches

Some data doesn't fit the model: payloads that aren't YAML, custom framing, keys you want to
handle by hand. For those, SpiriSynq exposes the Zenoh primitives it uses (publishers,
subscribers, queries, samples) through its own types, which share the core's Zenoh session.
Don't open a second Zenoh session with your language's Zenoh package for this: it would be a
separate Zenoh runtime.

:::::{tab-set}
:sync-group: lang

::::{tab-item} Python
:sync: python

The session's `node` exposes Zenoh directly. Use `node.put(key, payload, encoding=...,
attachment=...)` for a single sample. Iterate over `node.get(key, parameters=..., payload=...,
timeout=...)` for replies. For repeated sends, declare a publisher once.

```python
from SpiriSynq.session import current_session

node = current_session.get().node
publisher = node.publisher("files/data", reliable=True, block=True, priority="background")
try:
    publisher.put(b"chunk", encoding="zenoh/bytes", attachment=b"0")
finally:
    publisher.close()
```

The defaults are `priority="data"` and `reliable=False`. Priority takes a field priority name.
By default a reliable publisher waits on congestion and a best-effort publisher drops samples.
Set `block` explicitly to choose independently. A blocking put releases the Python GIL.

On the receiving peer, open the watch before starting the transfer. Allow time for Zenoh to
discover it. Read with `watch.recv(timeout)`, which returns a message or `None` on timeout.
Without a timeout it waits until a sample arrives or the watch closes.

- `node.watch("files/data")` uses Zenoh's FIFO. A full FIFO can stall other traffic.
- `node.watch("files/data", capacity=32)` queues up to 32 samples. If another arrives while
  full, the watch stops accepting samples immediately. Read the queued samples in order.
  Every subsequent `recv()` raises `OverflowError`. Close the watch, open a new one and ask the
  sender to resume at the first missing offset.

Call `watch.close()` when done. Reliability cannot recover a local overflow. Track offsets or
sequence numbers to detect gaps elsewhere in the transfer.
::::

::::{tab-item} TypeScript
:sync: typescript

:::{note}
The TypeScript API of the escape hatches isn't designed yet. It will follow Python's.
:::
::::
:::::
