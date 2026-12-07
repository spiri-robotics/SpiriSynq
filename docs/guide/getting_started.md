# Getting started

## Installation

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```bash
pip install SpiriSynq
```

SpiriSynq requires Python 3.13 or newer. The package ships the Rust core as a compiled
extension, in wheels for the common platforms.
:::

:::{tab-item} TypeScript
:sync: typescript

```bash
npm install spirisynq
```

SpiriSynq for TypeScript runs in a browser page. The package ships the Rust core compiled to
WebAssembly (`dist/pkg/`), an ES module with its types (`dist/src/`) and the `spirisynq` command
line, which runs on Node (see [Schemas and code generation](../cli.md#schemas-and-code-generation)).
npm has no package under that name yet (checked 2026-12-07). Until it does, build the package in
this repository (`make ts-build`, then `npm pack` in `ts/`) and install the tarball.

A bundler that handles WebAssembly imports, such as Vite, bundles the engine for you. Otherwise the
engine is one file, `dist/pkg/spirisynq_web_bg.wasm`, beside its glue `dist/pkg/spirisynq_web.js`:
serve both from your own origin, and name the engine if the page can't fetch it next to the glue.
The same module runs on Node too, which reads that file out of the package.

A browser can't find peers or listen for connections itself. It connects over a WebSocket to a
native peer that listens for it, and reaches the rest of the network through that peer. Any
SpiriSynq process can be that peer; on a machine without one, run
`synq zenoh serve --listen ws/0.0.0.0:10000` (see [The zenoh network](../cli.md#the-zenoh-network)).
A page served over `https` must use `wss`, so put TLS in front of the peer.

Open the session once, when the page starts:

```ts
import { synq } from "spirisynq";

await synq.open({ connect: "ws/robot1.local:10000", baseTopic: "dashboard" });
```

`connect` is the peer's endpoint, or a list of them. `baseTopic` is this page's base topic:
a browser has no hostname of its own (see [Topics](objects.md#topics)). The session is the
default for everything else on the page. `wasm` names where the engine comes from: a path, a URL or
the bytes of it. Leave it out when the engine sits next to the glue.
:::
::::

## Your first object

A syncable type declares fields, which are synced, and remote methods, which other processes can
call.

Both processes in this example need the type, so it goes in a module of its own.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

A syncable type is a dataclass that inherits from `SyncableObject`. Methods marked
`@remote_method` can be called from other processes. `counter_types.py`:

```python
from dataclasses import dataclass

from SpiriSynq.syncable_objects import SyncableObject
from SpiriSynq.remote_callables import remote_method


@dataclass
class Counter(SyncableObject):
    synq_type_id = "0b7e3c52-9a41-4f6d-8e2b-5c19d7a4f803:1"
    value: int = 0

    @remote_method
    def reset(self, to: int = 0) -> int:
        self.value = to
        return self.value
```

`synq_type_id` names the type on the network. A class in a package published on PyPI gets one
automatically; a class in a script or an unpublished module needs one written in.
:::

:::{tab-item} TypeScript
:sync: typescript

A syncable type is declared with `synq.type`, its name and its ID, then built up one step at a
time: fields, then methods. `t` describes each field's type. `counter.ts`:

```ts
import { synq, t } from "spirisynq";

export const Counter = synq
  .type("Counter", { id: "d6a1f9c4-2e7b-4b83-a5d0-8c3e6f1b9a27:1" })
  .fields({
    value: t.int(),
  })
  .remote("reset", {
    params: { to: t.int().default(0) },
    returns: t.int(),
    run(self, { to }) {
      self.value = to;
      return self.value;
    },
  });

export type Counter = synq.Instance<typeof Counter>;
```

Every function on a type takes the object as its first parameter, `self`, typed from the fields
declared before it. The ID names the type on the network; a TypeScript type always carries one.

This module is `Counter`'s declaration. A process in another language uses `Counter` by
importing its schema, not by declaring it again: see
[One declaration per type](../type_identity.md#one-declaration-per-type).
:::
::::

Every type has an ID that names it on the network, the same in every language. See
[Type identity and schemas](../type_identity.md).

The owner creates the object and changes it:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`counter.py`:

```python
import time

from counter_types import Counter

counter = Counter("./counter", synq_authoritive=True)
print(f"Publishing on: {counter.synq_absolute_path}")

while True:
    counter.value += 1
    time.sleep(1)
```

```
$ python counter.py
Publishing on: myhost/counter
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
import { Counter } from "./counter";

const counter = await Counter.own("./counter");
console.log(`Publishing on: ${counter.synq.topic}`);   // dashboard/counter

setInterval(() => {
  counter.value += 1;
}, 1000);
```
:::
::::

`./counter` is relative to this machine's base topic, which is its hostname by default. See
[Topics](objects.md#topics).

## Mirroring it from another process

In a second process, mirror the same topic. The mirror fetches the current state from the owner,
then follows every change:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from counter_types import Counter

mirror = Counter.from_topic("myhost/counter")
print(mirror.value)   # the owner's current value

mirror.reset(to=0)    # runs on the owner; returns 0
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
import { Counter } from "./counter";

const mirror = await Counter.mirror("myhost/counter");
console.log(mirror.value);         // the owner's current value

await mirror.reset({ to: 0 });     // runs on the owner; returns 0
```

`Counter.mirror` resolves once the mirror has the owner's state. A method takes its arguments
as one object, by name.
:::
::::

Calling `reset` on the mirror doesn't run the method body locally. It sends the call to the owner
and returns the owner's result. The owner's `value` changes to 0, and the mirror receives that
change like any other.

## Reacting to changes

Rather than polling a mirror, connect a callback to a field's signal:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
def on_value(value: int) -> None:
    print(f"value is now {value}")

mirror.events.value.connect(on_value)
```

Callbacks run on the session's thread pool, not your main thread, or on your asyncio loop if you
give the session one (see [Where callbacks run](callbacks.md#where-callbacks-run)).
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
const off = mirror.synq.on("value", (value) => {
  console.log(`value is now ${value}`);
});
```

`on` returns a function that disconnects the callback. Callbacks run on the page's event loop,
between your own code, never during it.
:::
::::

See [Reacting to changes](callbacks.md).

## Knowing whether the owner is there

A mirror can tell whether the object's owner is alive:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
print(mirror.synq_alive)
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
console.log(mirror.synq.alive);
```
:::
::::

See [Liveliness](liveliness.md).

## Cleaning up

Closing an object releases its network resources. Closing an authoritative object withdraws its
liveliness, so its mirrors see it go away.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

An object is closed when it is garbage collected. Call `obj.close()` to close it at a known time.
:::

:::{tab-item} TypeScript
:sync: typescript

An object stays open until you close it: JavaScript can't tell SpiriSynq when nothing refers to
it any more. Close it with `await obj.synq.close()`, or declare it with `await using`, which
closes it at the end of the block:

```ts
{
  await using counter = await Counter.own("./counter");
  // ...
}   // closed here
```

Closing the page closes its session, and every object in it.
:::
::::
