# Reacting to changes

There are two ways to run code when a field changes:

- **Callbacks declared on the class**, with `@on_change.owner` or `@on_change.mirror`. They are
  part of the type.
- **Signals on `events`**, which any Python code can connect to at run time. They are for your own
  program, not part of the type.

## Callbacks on the owner

`@on_change.owner("field")` runs a method on the owner every time that field changes, whatever
changed it: the owner's own code, a mirror's write, or a remote method. It is given the new value.

The robot's driver sets `current_a` many times a second. The team wants the highest current seen,
published as `peak_current_a`, so they can size the wiring. That is a rule about the battery,
whatever code sets `current_a`:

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

Fields an owner callback sets are published like any other change, so every mirror sees the new
peak.

Use an owner callback for a rule that must hold whenever a field changes, however it changes:
derived fields, clamping a value a mirror wrote, resetting state.

## Callbacks on mirrors

`@on_change.mirror("field")` runs a method on every mirror, each time a new value of that field
arrives.

`current_a` jumps around too much to read on the dashboard, so the dashboard wants a smoothed
value. The robot shouldn't spend its time or its network on something only displays need:

```python
@dataclass
class Battery(SyncableObject):
    current_a: float = 0.0
    smoothed_current_a: float = 0.0

    @on_change.mirror("current_a")
    def smooth_current(self, value: float) -> None:
        self.smoothed_current_a = 0.9 * self.smoothed_current_a + 0.1 * value
```

Fields a mirror callback sets change **only that mirror's copy**. They aren't published, so a
hundred dashboards don't each write their smoothed value back to the robot. If the owner later
publishes a value for the field, the owner's value replaces it.

Use a mirror callback for work every reader of the object needs, but the owner shouldn't do or
publish.

## Both kinds

- A callback can watch several fields: `@on_change.owner("charge_mah", "capacity_mah")`. It is then
  also given the name of the field that changed, as `field`.
- Setting the watched field inside its own callback doesn't run the callback again.

## Signals on `events`

Every field has a signal on `obj.events`, on the owner and on every mirror. It fires on every
change to that copy, whether the change was local or arrived from the network, including changes
made by callbacks:

```python
mirror = Battery.from_topic("robot1/battery")
mirror.events.smoothed_current_a.connect(update_gauge)
```

Connect to `obj.events` itself to hear about every field. Disconnect with the same callable.

Use signals for what your own program does with a change: drawing it, logging it, or, on the
owner, driving hardware:

```python
battery = Battery("./battery", synq_authoritive=True)
battery.events.charge_limit_percent.connect(charger.set_limit)
```

### Threads and asyncio

An object's changes are delivered one at a time, in the order they arrive: a field takes its new
value, and then its callbacks and signal handlers run. Keep them short: a slow one holds up the
changes to its object behind it. SpiriSynq's own network thread never runs your code, so a slow
callback never holds up the network.

When changes come faster than an object's callbacks keep up with, a field's change still
waiting is dropped when a newer one for that field arrives. Callbacks skip to the latest value,
in order, rather than falling further behind: SpiriSynq is lossy by design, and a field is its
latest value. Nothing else is dropped: not remote calls, liveliness or bad data, nor any value
of a field with its own receive hook, which may build one value from several. A call still sees
every change that reached the owner before it.

A signal handler can be async. A field callback can't: a mirror's callback changes only that
mirror's copy, and that can't last past its turn, while an async function runs on after it.

A session delivers changes where you tell it to, with one of two arguments:

`Session(executor=...)`
: Deliver on a `concurrent.futures.Executor`. This is the default, with a thread pool of the
  session's own. Each object's changes still come one at a time and in order, but different
  objects' changes are delivered in parallel. Your other threads can see a field change at any
  moment, as with any value shared between threads.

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
callback can wait for another object, but two objects whose callbacks wait for each other wait
until they time out.

Touch a loop's objects from the loop: a field set from another thread changes there, not between
your coroutine's steps, and SpiriSynq warns the first time it happens. A remote method that sets
fields should be `async def`, so it runs on the loop.

An `async def` signal handler delivered on a loop starts as a task on that loop, and runs beside
the changes after it. Delivered on an executor, it runs to the end, in an event loop of its own,
before the next change. SpiriSynq hands psygnal its own way to run async handlers for this
(`psygnal.set_async_backend`), unless your program gave it one first. An `async def`
`@on_change` method raises `TypeError` when its class is defined.

Give both, and changes are delivered on the loop while plain `def` remote methods run on the
executor (see [Remote methods](remote_methods.md)). The default session, opened on first use,
delivers on its thread pool. To get a loop's default session, open one with `loop=` and make it
the default with `as_default()`.

:::{admonition} Not in 1.0.0rc1
:class: warning

In 1.0.0rc1, `Session` takes neither argument. Changes are delivered on one network thread, which
your callbacks hold up. To hand values to asyncio, use `loop.call_soon_threadsafe`.
:::
