# Reacting to changes

There are two ways to run code when a field changes:

- **Callbacks declared on the type**, to run on the owner or on mirrors. They are part of the
  type.
- **Signals**, which your program connects to at run time. They are for your own program, not
  part of the type.

## Callbacks on the owner

An owner callback runs on the owner every time a field it watches changes, whatever changed it:
the owner's own code, a mirror's write, or a remote method. It is given the new value.

The robot's driver sets `current_a` many times a second. The team wants the highest current seen,
published as `peak_current_a`, so they can size the wiring. That is a rule about the battery,
whatever code sets `current_a`:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Decorate the method `@on_change.owner("field")`:

```python
from SpiriSynq import on_change


@dataclass
class Battery(SyncableObject):
    current_a: float = 0.0
    peak_current_a: float = 0.0

    @on_change.owner("current_a")
    def track_peak(self, value: float) -> None:
        if value > self.peak_current_a:
            self.peak_current_a = value
```

```python
battery.current_a = 31.0
battery.peak_current_a   # 31.0
battery.current_a = 12.0
battery.peak_current_a   # still 31.0
```
:::

:::{tab-item} TypeScript
:sync: typescript

Add it with `.onOwner(name, field, callback)`:

```ts
export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    current_a: t.float(),
    peak_current_a: t.float(),
  })
  .onOwner("track_peak", "current_a", (self, value) => {
    if (value > self.peak_current_a) {
      self.peak_current_a = value;
    }
  });
```

```ts
battery.current_a = 31.0;
battery.peak_current_a;   // 31.0
battery.current_a = 12.0;
battery.peak_current_a;   // still 31.0
```
:::
::::

Fields an owner callback sets are published like any other change, so every mirror sees the new
peak.

Use an owner callback for a rule that must hold whenever a field changes, however it changes:
derived fields, clamping a value a mirror wrote, resetting state.

## Callbacks on mirrors

A mirror callback runs on every mirror, each time a new value of a field it watches arrives.

`current_a` jumps around too much to read on the dashboard, so the dashboard wants a smoothed
value. The robot shouldn't spend its time or its network on something only displays need:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Decorate the method `@on_change.mirror("field")`:

```python
@dataclass
class Battery(SyncableObject):
    current_a: float = 0.0
    smoothed_current_a: float = 0.0

    @on_change.mirror("current_a")
    def smooth_current(self, value: float) -> None:
        self.smoothed_current_a = 0.9 * self.smoothed_current_a + 0.1 * value
```
:::

:::{tab-item} TypeScript
:sync: typescript

Add it with `.onMirror(name, field, callback)`:

```ts
.fields({
  current_a: t.float(),
  smoothed_current_a: t.float(),
})
.onMirror("smooth_current", "current_a", (self, value) => {
  self.smoothed_current_a = 0.9 * self.smoothed_current_a + 0.1 * value;
})
```
:::
::::

Fields a mirror callback sets change **only that mirror's copy**. They aren't published, so a
hundred dashboards don't each write their smoothed value back to the robot. If the owner later
publishes a value for the field, the owner's value replaces it.

Use a mirror callback for work every reader of the object needs, but the owner shouldn't do or
publish. A mirror callback runs only on mirrors that have the type's code, unless it is written
in [WASM](wasm.md).

## Both kinds

- A callback can watch several fields. It is then also given the name of the field that changed,
  as `field`.
- Setting the watched field inside its own callback doesn't run the callback again.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Name the fields in the decorator: `@on_change.owner("charge_mah", "capacity_mah")`.
:::

:::{tab-item} TypeScript
:sync: typescript

Give a list of fields: `.onOwner("recompute", ["charge_mah", "capacity_mah"], (self, value,
field) => ...)`.
:::
::::

## Signals

Every field has a signal, on the owner and on every mirror. It fires on every change to that
copy, whether the change was local or arrived from the network, including changes made by
callbacks. There is also a signal for every field at once.

Use signals for what your own program does with a change: drawing it, logging it, or, on the
owner, driving hardware.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The signals are on `obj.events`:

```python
mirror = Battery.from_topic("robot1/battery")
mirror.events.smoothed_current_a.connect(update_gauge)
```

```python
battery = Battery("./battery", synq_authoritive=True)
battery.events.charge_limit_percent.connect(charger.set_limit)
```

Connect to `obj.events` itself to hear about every field. Disconnect with the same callable.
:::

:::{tab-item} TypeScript
:sync: typescript

Connect with `obj.synq.on(field, callback)`, which returns a function that disconnects it:

```ts
const mirror = await Battery.mirror("robot1/battery");
const off = mirror.synq.on("smoothed_current_a", updateGauge);
```

```ts
const battery = await Battery.own("./battery");
battery.synq.on("charge_limit_percent", (percent) => charger.setLimit(percent));
```

`obj.synq.on((field, value) => ...)`, without a field, hears about every field.
:::
::::

### Where callbacks run

An object's changes are delivered one at a time, in the order they arrive: a field takes its new
value, and then its callbacks and signal handlers run. Keep them short. A slow synchronous handler
can hold up other objects in the same session.

When changes come faster than an object's callbacks keep up with, a field's change still
waiting is dropped when a newer one for that field arrives. Callbacks skip to the latest value,
in order, rather than falling further behind: SpiriSynq is lossy by design, and a field is its
latest value. Nothing else is dropped: not remote calls, liveliness or bad data, nor any value
of a field with its own receive hook, which may build one value from several. A call still sees
every change that reached the owner before it.

A signal handler can be async. A field callback can't: a mirror's callback changes only that
mirror's copy, and that can't last past its turn, while an async function runs on after it.

::::::{tab-set}
:sync-group: lang

:::::{tab-item} Python
:sync: python

By default, a session delivers incoming changes and synchronous calls on the session's Rust driver thread.
That thread applies the change and emits the Psygnal signal inline. A slow handler delays
later changes and calls on that session. Zenoh can still receive data and route replies
to blocking callers.
A local assignment emits its signal on the assigning thread.

Each incoming receive hook, field assignment including its synchronous signal handlers, and
individual field callback gets a separate time budget. Local assignments outside delivery
are exempt. The same limits apply to synchronous remote methods and each generator step.

```python
session = Session(handler_timeout=0.1, handler_cutoff=0.2, handler_policy="inject")
```

Times are in seconds. If a step takes longer than **100 ms**, SpiriSynq raises
`TimeoutError` when it returns. Change delivery logs the error and continues. Earlier
changes and side effects remain. The policy determines what happens if the step is
still running at **200 ms**.

| `handler_policy` | Action at the cutoff |
| --- | --- |
| `"inject"` (default) | Ask CPython to raise `TimeoutError` in the delivery thread once. |
| `"abort"` | Abort the entire process, including other sessions, without normal cleanup. |
| `"return-only"` | Wait for a return or yield, however long that takes. No interruption. |

:::{warning}
Injection can interrupt a critical section or cleanup. The handler's own exception
handler may miss it. Blocking I/O and native code can delay it indefinitely. Catching the
exception does not make a late result valid. For work that must finish atomically, use
`"return-only"` with timeouts in the operation itself, or dispatch async work.
:::

The timeout must be positive and, for injection and abort, shorter than the cutoff.

`Session(loop=...)`
: Deliver on an asyncio event loop, each change as a callback of its own. A field changes only
  between your coroutine's steps, never between two lines without an `await` between them, as in
  TypeScript.

```python
import asyncio

from SpiriSynq import Session


async def main():
    with Session(loop=asyncio.get_running_loop()).as_default():
        mirror = await Battery.from_topic.as_async("robot1/battery")
        mirror.events.current_a.connect(print)  # runs on this loop
        await asyncio.Event().wait()
```

Anything that waits for the network blocks when called as is, and has an `as_async()` form to
await instead: `Battery.from_topic.as_async(...)`, `mirror.synq_rehydrate.as_async()`, and
`mirror.m.as_async(...)` for a remote method `m`. On a loop, use the `as_async()` forms. The
blocking ones work, but hold up the loop, and every change with it, until they're done. A
callback that waits for another object can hit the process cutoff. Avoid circular waits.

Set fields on the session's loop when it has one. SpiriSynq warns the first time another
thread sets one. Use `as_default()` to make a session with a loop the default.

An `async def` signal handler runs as a task on the emitting loop or, if there is none,
on SpiriSynq's background asyncio loop. It can overlap later changes. SpiriSynq supplies
Psygnal's async backend unless the program already set one. A field callback decorated
with `@on_change` must be synchronous.
:::::

:::::{tab-item} TypeScript
:sync: typescript

Signal handlers and callbacks run on the page's event loop, each change as a task of its own.
They never run in the middle of your code, so a field doesn't change between two lines that
read it, unless there is an `await` between them.

An `async` handler runs to its first `await` in its turn, and the rest beside the changes after
it, as any promise does. An `async` `onOwner` or `onMirror` callback throws `TypeError` when the
type is declared.
:::::
::::::
