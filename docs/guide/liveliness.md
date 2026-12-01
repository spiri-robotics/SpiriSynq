# Liveliness

## Whether the owner is alive

Every authoritative object announces that it's alive, using a Zenoh liveliness token. Each
object has its own token, including objects nested in other objects. Mirrors don't announce
themselves.

A mirror reports whether its owner is alive, and emits a signal when the owner goes away or comes
back:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
mirror = Counter.from_topic("myhost/counter")
print(mirror.synq_alive)

mirror.synq_signal_alive.connect(lambda alive: print("owner alive:", alive))
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
const mirror = await Counter.mirror("myhost/counter");
console.log(mirror.synq.alive);

mirror.synq.onAlive((alive) => console.log("owner alive:", alive));
```
:::
::::

That is all a mirror does. When the owner goes away, the mirror keeps its last known state and
stays declared: it still follows field writes from the other processes in range, and only remote
method calls fail. When the owner comes back, the mirror doesn't fetch its state again on its own.
Your callback decides what to do.

### When a departure is noticed

- The owner closes the object, or exits normally: at once.
- The owner's process is killed: at once, because its network connection closes. Closing a
  browser tab is the same.
- The owner's process stops responding, or the network between you fails: after Zenoh's lease runs out,
  about 10 seconds with the default configuration. The lease is set in the Zenoh configuration.

## Whether anyone is listening

An owner can tell whether any other process is subscribed to its object, or to one of its
fields, so it can avoid work nobody will see. It learns this from Zenoh's matching status on its
publishers, not from tokens.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
battery.synq_has_listeners()           # anyone subscribed to any field
battery.synq_has_listeners("voltage")  # anyone subscribed to this field
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
battery.synq.hasListeners();            // anyone subscribed to any field
battery.synq.hasListeners("voltage");   // anyone subscribed to this field
```
:::
::::

An owner that accepts incoming writes on a field is itself subscribed to it, so for that field
the answer is always yes. See
[Publishing only when someone is listening](objects.md#publishing-only-when-someone-is-listening).

## Discovery

The session can list the objects on the network. Liveliness tells you which objects are alive
right now; each object's metadata tells you its topic, owner (its session's zenoh id), type `$id`
and base types.

The search can be narrowed to one type, which finds objects of that type and of the types
derived from it; to the topics under a prefix; and by how long to wait for answers.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from SpiriSynq.session import current_session

for metadata in current_session.get().list_topics(type_filter=Counter):
    print(metadata["topic"], metadata["type"], metadata["owner"])
```

`type_filter` is a syncable class, a type `$id`, or a class name such as `"Counter"`. `prefix`
limits the search to topics under one, and `timeout` is how long to wait, in seconds.
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
import { synq } from "spirisynq";

for await (const found of synq.session().listTopics({ type: Counter })) {
  console.log(found.topic, found.type, found.owner);
}
```

Objects arrive as they answer. `type` is a syncable type, a type `$id`, or a type name such as
`"Counter"`. `prefix` limits the search to topics under one, and `timeout` is how long to wait,
in milliseconds.
:::
::::
