# Overview

SpiriSynq keeps objects in sync across processes, machines and languages. You declare a type, as
a Python dataclass or a TypeScript schema, give an instance a topic, and every other process that
mirrors that topic sees its fields change. Other processes can call its methods, too.

SpiriSynq runs over [Zenoh](https://zenoh.io). It doesn't need a router: peers on a network find
each other directly.

## The pieces

**Objects.** A syncable object is a dataclass that lives at a *topic*, a slash-separated name
such as `myhost/robot`. Each field is published on its own key under that topic, for
example `myhost/robot/battery`.

**Authoritative objects and mirrors.** Exactly one process owns an object: its instance is
*authoritative*. It answers remote method calls and serves the object's full state to newcomers.
Every other process holds a *mirror*, which stays up to date and forwards method calls to the
owner. Field writes go both ways: any process can set a field, and every process following that
field applies what arrives. A field can be marked read-only from the network on the authoritative
object.

**Links.** A field can hold another syncable object. On the wire that field is a link to the
other object's topic, so each object is published once, at its own topic, however many objects
refer to it.

**Liveliness.** Each authoritative object announces that it's alive. Mirrors can tell when the
owner goes away and when it comes back.

**Code on the object.** Code you put on a syncable object runs in one of three places:

| Trigger | Wherever it's used | On the owner | On mirrors |
| --- | --- | --- | --- |
| Read | `@property` | | |
| Called | Methods | | |
| Remote call | | `@remote_method`, `@remote_method_raw` | `@m.before_call`, `@m.after_call` |
| Field changes | | `@on_change.owner` | `@on_change.mirror` |

**WASM.** Any of these can be written in WebAssembly instead of plain Python. Then it ships with the type, and runs the same way in every language SpiriSynq supports.

**Types.** Every object type has a JSON Schema, with a stable identity (`$id`). The schema is
what other processes, other languages and SpiriSynq's own core know about your type.

## The Rust core

The protocol is implemented once, in a Rust library. Each language's package is a binding over it.
You declare types the way your language does; the binding turns each type into a JSON Schema and
hands it to the core, which works out the object's keys from the schema and does the networking.
Every binding uses the same core and the same schemas, so an object can be mirrored from any of
them, whichever language declared its type.

For why SpiriSynq is built this way, see [Design and background](design.md). For what it sends
over Zenoh, see [Wire protocol](protocol.md).
