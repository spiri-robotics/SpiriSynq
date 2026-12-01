# Design and background

This page explains why SpiriSynq exists, what it does better than the alternatives, and why it
works the way it does. The rest of the docs say *what* SpiriSynq does; read this when you want to
know *why*, or whether it fits your problem.

## What it's for

SpiriSynq is the state plane for a distributed sensing network: drones, radar, fixed cameras and
edge compute spread across a site, with ground stations, web dashboards and cloud services watching.
The work is shared state. Sensors write detections into a track, a fusion process writes back
what the track is, and every consumer sees the same picture.

The links are mixed. Fixed sensors sit on wired Ethernet, and drones come and go over lossy,
narrow radio links. SpiriSynq treats a camera on fiber and a drone on radio as the same kind of
peer, with the same protocol, discovery and types, and no single point of failure.

You declare the state as a type, a Python dataclass or a TypeScript schema, as you would for one
process, and every copy of it, in any process and any language, stays up to date.

## Compared with ROS 2 and DDS

### Only what changed goes over the link

ROS 2 publishes whole messages: every field is sent again each time anything in the message
changes. Most of a message doesn't change. Across 17 common ROS 2 message types, about 68% of
fields, and 74% of their fixed-size bytes, are static or close to static (frame ids, calibration,
covariances). Military message vocabularies have the same shape: in the NIEM USMTF vocabulary,
about 75% of elements are static or set once. A `CameraInfo` published with every frame is 97%
static.

SpiriSynq sends each field on its own key, only when it changes, and a newcomer fetches the static
part once. On a bandwidth-limited radio link, that's capacity freed for the data that's actually
changing, and smaller sends that queue less: measured over a 9.6 kbit/s link with 0–5% loss, a
fast-changing field arrived 2–7 times fresher sent per field than sent as one whole message.

Two caveats. Large sensor payloads, such as image pixels or point clouds, change on every send,
so sending per field saves little there. And a field sent only when it changes stays wrong if
that one update is lost, so mark slow-changing fields that matter
reliable (see [Field settings](guide/objects.md#field-settings)).

### Types are known at run time

A ROS 2 node needs a message's definition when it's built. Generic tools and dynamic types are
only recently arriving there.

Every SpiriSynq object serves its own schema. Any process can mirror an object it has never seen
before, with no generated code: `synq topic rehydrate` prints any object, a dashboard can show
one, and a mirror in another language builds itself from the schema it fetches from the owner.
Code that should be checked against a type when it's built still can be: the declaring project
exports the type's schema, and other projects generate typed code from that file (see
[Sharing types between projects](guide/sharing_types.md)).

### Types can grow

Adding a field doesn't break anyone. An older reader doesn't subscribe to a key it doesn't know,
and ignores a field it doesn't know in a value it receives. A newer reader of an older owner
keeps the new field's default. Owners and mirrors can be upgraded one at a time, so a message
layout chosen early isn't a decision you're locked into.

### Upgrades stay backwards compatible

Code can travel with a type. When a field is replaced, a [WASM property](guide/methods.md) with
the old field's name can work out its value from the new fields. A reader that builds its mirror
from the owner's schema (another language, a dashboard, `synq`) gets the property with the
schema, so it keeps reading the old name while the type moves on. The same goes for decoding a
new encoding: the hook ships with the type.

## Compared with MQTT, Redis and NATS

These need a broker that every node can reach. On a radio link, that means TCP over a lossy link
to a server, and the broker is a single point of failure for the whole network.

SpiriSynq has no broker. Peers find each other by multicast scouting and talk directly; a drone
and a laptop on the same radio network need nothing between them, and losing one machine doesn't
take down the others. Routers are optional: use them to cross networks, or to enforce access
rules (see [Security](#security)).

## Why Zenoh underneath

SpiriSynq runs on [Zenoh](https://zenoh.io), an open, Eclipse-governed transport built for
constrained and lossy networks, and adds no transport of its own: every SpiriSynq message is an
ordinary Zenoh put, query, reply or liveliness token. Zenoh gives it peer-to-peer discovery,
queries as well as pub/sub, wildcard keys, priority and reliability per message, liveliness, and
the same protocol over TCP, UDP, serial, WebSockets and shared memory. It's also where the ROS
community itself is turning for long-haul and lossy links.

Because it's all plain Zenoh, you can watch and poke at SpiriSynq's traffic with any Zenoh tool,
and with [`synq`](cli.md).

## One owner, many mirrors

Every object has exactly one owner: the process that created it with `synq_authoritive=True`.
Every other copy is a mirror.

A distributed object could instead let every copy be equal, and merge concurrent writes (a CRDT),
or elect a leader. SpiriSynq doesn't. Robot state almost always has a natural owner: the process
attached to the battery knows its voltage, the camera service knows its exposure. Giving that
process the object's queries and its liveliness token keeps the model simple, and puts the code that decides what a value
*means* (clamping it, rejecting it, acting on it) in one place.

### Every peer applies every write

A mirror can set a field: it puts the value on the field's key, like anyone else. Every process
following that key applies the put in the order it arrives, whoever sent it. The owner does not put
the write out again, because everyone who could hear it already has it.

This matters when two mirrors write the same field at once. Peers that see the writes in different
orders end up with different values for a while. Soft state heals it: a per-field refresh brings
back what the owner holds, and a state fetch brings the whole object (see
[How fields sync](guide/objects.md#how-fields-sync)). SpiriSynq is best-effort by design. A Zenoh
router that keeps samples and replicates them can bring an owner up to date on writes it missed
while out of range; SpiriSynq works with such a router, and doesn't need one.

The authoritative object stays the process that answers queries and holds the liveliness token. It
is not a referee for writes. With the owner out of range, peers keep exchanging field writes, and
only remote method calls fail (see [Liveliness](guide/liveliness.md)). What an owner's callbacks do
to a write is published as usual, so an owner that clamps a value ends up publishing its own (see
[Callbacks](guide/callbacks.md)).

One field setting is the exception. A field with `<field>_ignore_incoming` is the owner's alone:
mirrors ignore other mirrors' writes to it and take only the owner's.

SpiriSynq 0.x applied writes in arrival order everywhere. 1.0.0rc1 made the owner a referee for
every write, so that copies converged on one value. That cost more than it was worth in a
best-effort system: every write went through one process, and peers stopped sharing state when that
process was away. 1.0 applies writes everywhere again.

### No consensus, no failover

There's nothing to elect: if the owner goes away, its object has no owner until it comes back.
Mirrors keep the last values they had, and report that the owner is gone (see
[Liveliness](guide/liveliness.md)). SpiriSynq doesn't stop you from creating two owners on one
topic, but what happens then is undefined.

If you need an object to survive its owner, keep its state where the owner can recover it, or
run a standby that creates the object when the owner's token disappears.

## One key per field

Each field is published on its own key, `<topic>/<field>`, rather than the whole object being
sent on one key. That costs a little more per message, and buys:

- **Small updates.** Setting one field sends one value.
- **Settings per field.** A field's priority, reliability and encoding are its own, so an
  object can hold both telemetry and video frames.
- **Access control per field.** Zenoh's access rules work on keys, so they can let a process
  set one field and not another.
- **Plain Zenoh access.** Any Zenoh client can subscribe to one value without knowing
  SpiriSynq.

It also means there's no transaction across fields. Setting two fields is two puts, and a mirror
can see one before the other. To change values together, put them in a dataclass that's sent
whole (a plain or frozen dataclass, not a `SubSyncableDataclass`).

### Subscriptions are worked out from the type

An object subscribes to exactly the keys its type defines, never to `<topic>/**`. Keys the type
doesn't know never reach it, names beginning `sr_` stay free for SpiriSynq's own queries, and
fields whose key begins with `@` (on-demand streams, such as camera frames) aren't matched by
anyone's wildcards, so they cost nothing until someone asks for them.

## Nested objects are links

A field can hold another syncable object. On the wire that field is a link, `!Link <topic>`, and
the child is published once, at its own topic.

In 0.x, a child was published twice: on its own key and again inside its parent. The parent's
full state carried the child's state too. That duplication made each change cost more, and made
it unclear which copy was the truth. With links, each object has one place on the network,
objects can refer to each other without limit (including in lists and dicts), and a child can outlive
its parent.

## Liveliness instead of tombstones

SpiriSynq 0.x told mirrors that an object was gone by sending a delete when the owner shut down cleanly. A
process that crashed, lost power or dropped off the network sent nothing, so its mirrors never
found out.

SpiriSynq 1.0's owners each hold a Zenoh liveliness token instead. Zenoh withdraws the token when its
session ends, however it ends: at once when the process dies and its connection closes, and
after the lease expires (about 9 s with Zenoh's defaults) when the process freezes or the link
goes silent.

## The schema is the common language

Each object type is described by a JSON Schema, with a few `x-` keywords of SpiriSynq's own. The
Rust core never sees a Python class or a TypeScript type: it gets the schema, works out the
object's keys from it, and does the networking. Every other language builds the type from the
same schema, exported with the declaring code or fetched from an owner.

A type is declared once, in one language; past that declaration, its schema is its definition.
Nothing declares a type a second time in another language, so there is never a second source of
truth to drift from the first (see
[One declaration per type](type_identity.md#one-declaration-per-type)).

JSON Schema was chosen because it already exists, has validators in every language, and describes
the values that cross the network directly, rather than one language's view of them.

### Identity comes from where the code is published

A type's `$id` names it across every process and language (see
[Type identity and schemas](type_identity.md)). By default it's taken from the PyPI distribution
the class belongs to, so the name of a type is tied to where its code is published, and two
packages can't claim the same type by accident. A class outside a package names itself with a
UUID, and so does every TypeScript type: a module can't tell at run time which npm package it
came from.

### No rules for changing a type

Adding fields is always safe (see [Types can grow](#types-can-grow)). Beyond that, SpiriSynq
doesn't check that two versions of a type are compatible, or translate between them. Evolution
rules are hard to get right in general, and the people who own a type know better than a library
what "compatible" means for it. SpiriSynq gives them the tools instead, such as WASM properties
standing in for replaced fields, and at most reports that two processes disagree.

## YAML on the wire

Payloads are YAML. It's text: you can read a field's value with any Zenoh tool, and type one in
with `synq topic put`. Unlike JSON, it has tags, which carry what a value is (`!Link`, `!Gps`,
`!!binary`) without wrapping it in an envelope.

Full YAML is a large language, and parts of it are traps, so SpiriSynq uses a strict subset:

- Only `true`, `false`, `null` and numbers are typed; everything else is a string. `on`, `yes`
  and `0755` don't turn into booleans or octal numbers.
- No anchors or aliases, so a small message can't expand into a huge one.
- No language tags such as `!!python/object`, so reading a message never runs code.

The subset is parsed and written in the Rust core, never by a binding, so every language reads
the wire the same way.

Binary data doesn't have to go through YAML. `bytes` travel as `!!binary` by default, but a field
can choose its own encoding, such as raw JPEG, with
[custom encoding](guide/objects.md#custom-encoding) hooks.

## Code that travels with the type

A mirror in another language gets a type's fields from its schema, but not the behaviour written
in the declaring language: a property computed from fields, or a hook that decodes a custom
encoding. Code
written in WASM instead ships inside the schema, and runs the same way in every language (see
[Writing code in WASM](guide/wasm.md)).

It runs in a sandbox, because it comes from another process: no files, no environment, no
network, a time and memory limit on every call, and a fresh instance for each call.

## Security

SpiriSynq has no authentication or authorization of its own. **Access control is Zenoh's job.**

Every SpiriSynq operation is a Zenoh message on the object's keys, so Zenoh's access control
rules cover all of it: who may set a field (put on its key), call a method (query its key), or
own an object (declare its queryables and liveliness token). The rules apply to traffic that
passes through a Zenoh node enforcing them, so a deployment that relies on them should route
traffic through routers rather than letting peers connect directly.

Two design choices follow from this:

- **Sources are for consistency, not trust.** SpiriSynq tells the owner's values from others' by
  Zenoh's `SourceInfo`, which the sender writes itself. That keeps mirrors in agreement; it
  doesn't stop anyone who can put on a key from claiming to be the owner. The access rules do.
- **Variable parts go in the key.** A remote method can take part of the key tree
  (`read/data/{path:**}`), so a router rule can allow `@read/data/public/**` and refuse the rest.
  Values are escaped so that each has exactly one key, and a rule can't be sidestepped by escaping
  a character that didn't need it.

## One core, many languages

The protocol is implemented once, in Rust, and every language binding uses that implementation.
Re-implementing a protocol in each language means each one drifts: in what it accepts, in how it
writes values, in its corner cases.

The core is *sans-I/O*: it takes events from the network and returns the commands to carry out,
with no threads, clock or async runtime of its own. That's what lets the same engine run under
Zenoh natively, in tests with an in-memory network, and in a browser over a WebSocket.

## What SpiriSynq doesn't do

- **Persistence or history.** An object's state lives in its owner's memory. SpiriSynq keeps no
  log of past values; record them yourself if you need them.
- **Consensus or failover.** See [above](#no-consensus-no-failover).
- **Transactions across fields or objects.** See [One key per field](#one-key-per-field).
- **Type evolution.** See [No rules for changing a type](#no-rules-for-changing-a-type).
- **Talking to 0.x.** 0.x and 1.0 peers can't understand each other (see
  [Moving from 0.x](python/migration.md)).
