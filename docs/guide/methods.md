# Methods and properties

Ordinary methods and properties on a syncable object run **wherever you use them**: on the owner's
copy when the owner calls them, on a mirror's copy when a mirror does. They work on the fields of
that copy, and nothing goes over the network.

They are code in the language that declared the type, so only processes in that language, with
the type's code, can run them. To run them on every mirror, in any language, write them in WASM:
see [Writing code in WASM](wasm.md).

The examples on this and the following pages use one type: the battery of a robot. A process
on the robot owns the `Battery`. A ground station and a web dashboard mirror it.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from dataclasses import dataclass

from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Battery(SyncableObject):
    charge_mah: float = 0.0
    capacity_mah: float = 5000.0
    current_a: float = 0.0

    @property
    def percent(self) -> float:
        return 100 * self.charge_mah / self.capacity_mah

    def minutes_left(self, draw_a: float) -> float:
        return (self.charge_mah / 1000) / draw_a * 60
```
:::

:::{tab-item} TypeScript
:sync: typescript

`.property` and `.method` add them, after the fields they use:

```ts
import { synq, t } from "spirisynq";

export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    charge_mah: t.float(),
    capacity_mah: t.float().default(5000),
    current_a: t.float(),
  })
  .property("percent", (self) => (100 * self.charge_mah) / self.capacity_mah)
  .method("minutes_left", (self, { draw_a }: { draw_a: number }) =>
    (self.charge_mah / 1000 / draw_a) * 60,
  );

export type Battery = synq.Instance<typeof Battery>;
```

A method takes `self`, and its arguments as one object.
:::
::::

## Properties

A property is a value worked out from the fields, and read like a field:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
mirror = Battery.from_topic("robot1/battery")
mirror.percent   # 62.5
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
const mirror = await Battery.mirror("robot1/battery");
mirror.percent;   // 62.5
```
:::
::::

Properties keep old readers working when a type changes. The battery used to publish a
`percent` field. It now publishes `charge_mah` and `capacity_mah`, which say more. Dashboards
written before the change still read `percent`, and the property gives it to them.

Use a property for a value fully determined by the fields: one you'd otherwise publish as a
redundant field, or one a removed field's readers still need.

## Methods

A method can take arguments, unlike a property. The ground station wants to know how long the
battery lasts at the draw its planned mission needs:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
mirror.minutes_left(draw_a=12.0)   # 15.6
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
mirror.minutes_left({ draw_a: 12.0 });   // 15.6
```
:::
::::

The answer depends on an argument the owner doesn't know, and asking the owner would be a round
trip for arithmetic the ground station can do itself.

A method can also set fields. On a mirror, that is a write like any other: it is published, and
every process following the field applies it (see
[Writes from mirrors](objects.md#writes-from-mirrors)).

Use a method for a calculation over the fields that readers need. For work that must happen on
the owner, use a [remote method](remote_methods.md).
