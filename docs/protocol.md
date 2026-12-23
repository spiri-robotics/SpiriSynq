# Wire protocol

This page describes what SpiriSynq sends over Zenoh: the keys, the payloads, and what each side
does with them. It's for debugging, for watching traffic with plain Zenoh tools, and for anyone
who needs to talk to SpiriSynq objects without the library.

To use SpiriSynq from another language, prefer the Rust core over a new implementation of this
page (see [Languages](languages.md)): the core is the reference, and every binding built on
it behaves the same way. Where this page and the core disagree, the core is right; the protocol
is defined in `rust/spirisynq-core/src/wire.rs`.

Everything here is plain Zenoh 1.x: puts, queries, replies and liveliness tokens. There's no
SpiriSynq framing or handshake. The examples were captured from 1.0.0rc1, with this type, owned
at `myhost/probe`:

```python
@dataclass
class Gimbal(SubSyncableDataclass):
    """A gimbal."""
    pitch: float = 0.0

@dataclass
class Probe(SyncableObject):
    """A probe."""
    synq_type_id = "6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42:1"
    speed: float = field(default=0.0, metadata={"help": "metres per second"})
    blob: bytes = b""
    gimbal: Gimbal = field(default_factory=Gimbal)

    @remote_method()
    def add(self, a: int, b: int = 0) -> int:
        """Add two numbers."""
        return a + b

    @remote_method()
    def fail(self) -> None:
        raise ValueError("nope")
```

## Keys

An object lives at its **topic**, a Zenoh key with no wildcards, such as `myhost/probe`. A binding
prepends the owner's base topic (its hostname, or `SPIRI_SYNQ_BASE_TOPIC`) to a relative topic;
on the wire there's only the full topic.

Under the topic:

| Key | Declared by | What |
| --- | --- | --- |
| `<field>`, `<field>/<sub-field>`… | owner and mirrors | puts of field values |
| `@<field>` | owner | puts of an on-demand field |
| `@<method key>` | owner's queryable | remote calls |
| `sr_rehydrate`, with `?type=<the $id>` | owner's queryable | the object's full state of one type |
| `sr_metadata`, `sr_metadata/<type>` | owner's queryable | the object's address, owner and types |
| `sr_object_schema`, `sr_type_schema/<type>` | owner's queryable | the type's schema |
| `sr_code/<hex>` | owner's queryable, if the type has WASM code | code, by SHA-256 |
| `sr_alive/<zid>` | owner's liveliness token | the owner is alive, in session `<zid>` |

A key chunk beginning `sr_` is reserved. Fields and remote methods share the space under the
topic, and no two members' keys may overlap; the core checks this when it loads a schema.

### Type key chunks

`sr_metadata/<type>` and `sr_type_schema/<type>` are mounted once for the object's type and once
for each of its bases (`x-bases`). `<type>` is the type's `$id` without its version, as one
chunk:

| `$id` | Key chunk |
| --- | --- |
| `urn:pypi:<dist>:<version>:<path>` | `pypi:<dist>:<path>`, with the distribution name normalized as PEP 503 does |
| `urn:uuid:<uuid>:<version>` | `uuid:<uuid>`, in lowercase |
| any other URI | `uri:<URI>`, escaped as below |

So `**/sr_metadata/uuid:6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42` finds every `Probe`, whatever its
version.

## Payloads

Every payload SpiriSynq writes or reads itself is a YAML document with the encoding
`application/yaml`. Other encodings pass through to the binding untouched: they belong to fields
with [custom encoding](guide/objects.md#custom-encoding), and to raw remote methods.

The YAML is a strict subset of YAML 1.2. A reader must reject anything outside it, and a writer
must stay inside it:

- Scalars follow YAML 1.2's JSON schema: `true`, `false`, `null`, JSON-style numbers, `.inf`,
  `-.inf` and `.nan` are typed; every other plain scalar is a string (`on`, `yes`, `0755` and
  `1_000` are strings). A string that would read as something else is quoted.
- A plain scalar with no text (`key:`) is an error, not `null`.
- Integers fit in 64 bits; a float too large to be finite (`1e999`) is an error.
- No anchors or aliases, directives, multiple documents, non-scalar mapping keys, duplicate keys,
  or text that isn't UTF-8. Nesting stops at 128 levels.
- Local tags (`!Link`, `!Gimbal`) are allowed. The only `!!` tag is `!!binary`; verbatim tags
  (`!<...>`) are errors.

Values travel as their schema describes them:

| Value | On the wire | Schema |
| --- | --- | --- |
| `int`, `float`, `str`, `bool`, `None` | plain scalars | `integer`, `number`, `string`, `boolean`, `null` |
| list, tuple, set | a sequence | `array` (`uniqueItems` for a set; `prefixItems` for a fixed tuple) |
| dict | a mapping | `object`, with `additionalProperties`; integer keys add `x-key-type: integer` |
| `bytes` | `!!binary "AAE="` | `contentEncoding: base64`, `x-yaml-tag: "!!binary"` |
| an enum | its value | `enum`, `x-python-type` |
| a dataclass | a mapping tagged with its name: `!Gimbal {pitch: 3.0}` | `$ref` into `$defs`, whose entry has `x-yaml-tag` |
| a syncable object or a `Link` | `!Link myhost/camera`, the target's topic | `type: string`, `x-yaml-tag: "!Link"`, and `x-link: <$id>` for a typed link |
| a `str`, `int` or `float` subclass with a `yaml_tag` | the value, tagged | the base type, with `x-yaml-tag` |

A local tag no type claims is bad data for the field it arrived on, not an error for the whole
object.

## Fields

### Puts

Setting a field is one put on its key, with the field's QoS:

```
key       myhost/probe/speed
encoding  application/yaml
payload   2.5
```

- A field whose type is a `SubSyncableDataclass` (`x-sync: fields` in its `$defs` entry) has a key
  for each of its own fields, recursively: setting `probe.gimbal.pitch` puts `3.0` on
  `myhost/probe/gimbal/pitch`. Assigning the whole dataclass puts the tagged mapping on
  `myhost/probe/gimbal`.
- Any other dataclass, and every container, is sent whole on its field's key.
- A field with custom encoding sends whatever its hook sends: any payload, encoding and
  attachment, possibly as several puts.

Every put carries a Zenoh `SourceInfo`: the sending publisher's entity id (its session's `zid`
plus the publisher's `eid`) and a sequence number. Zenoh doesn't add it; SpiriSynq does.

### Who applies what

- **Every process** following a field's key applies every put on it, in the order the puts
  arrive, whoever sent them. The only puts dropped are the ones its own publishers sent, which
  `SourceInfo` names. A put with no `SourceInfo` is such a put from someone else: it counts.
- **The owner** runs its callbacks over what it applied, and publishes what they change as an
  ordinary put. It does not put the write it was given out again: every process that could hear
  it has it.
- **A field that ignores incoming writes** (`<field>_ignore_incoming`) is the owner's alone: the
  other processes take only puts whose `SourceInfo` names the owner's session, and drop the rest.
  The owner is the session named by the newest `sr_alive` token, or, before a token is seen, the
  session that answered the state fetch. A put with no `SourceInfo` is never the owner's.

For example, a plain Zenoh client putting `9.0` on `myhost/probe/speed` produces one sample on that
key. The owner applies it, and so does every process following the field.

### QoS

A field marked `<field>_reliability = qos.reliable` is sent reliably, with congestion control
`Block`; other fields are best effort, with `Drop`. Priorities map one to one onto Zenoh's. A
field's custom encoding hook may send one value with its own QoS; that put goes out on the same
key with the publisher's `SourceInfo`, so every reader still takes it as the publisher's.

### On-demand fields

A field with `<field>_on_demand = True` is a stream, not state. Its key chunk is `@<field>`:
Zenoh's wildcards never match a chunk that begins with `@`, so nobody receives it without asking
for it by name. Mirrors subscribe to it only when asked, the state fetch leaves it out, and the
owner publishes it only while someone listens. Its last value can be fetched on its own (see
below).

## Full state: `sr_rehydrate`

A mirror subscribes to its field keys first, then queries `<topic>/sr_rehydrate`. The owner
answers with one reply for each field, on that field's key and exactly as its put would be, then
a done reply:

```
GET myhost/probe/sr_rehydrate
  myhost/probe/speed         application/yaml    2.5
  myhost/probe/blob          application/yaml    !!binary "AAE="
  myhost/probe/gimbal        application/yaml    !Gimbal\npitch: 3.0
  myhost/probe/sr_rehydrate  x-spirisynq/done    (empty)
```

- The query must accept replies on any key (`ReplyKeyExpr::Any`).
- Fields never set, fields marked `x-skip-rehydrate`, and on-demand fields are left out.
- A value that arrives as a live put while the fetch is under way wins over the fetched one for
  that key.
- With the selector parameter `field=<key>` (`sr_rehydrate?field=@frame`), the owner answers with
  that one on-demand field's last value instead.
- The request names the type it wants, as a selector parameter: `type=<the $id>`, version included.
  The owner compares the requested identity with its own `$id` and each of its `x-bases`.
  As in discovery, PyPI and UUID identities match across versions. Other URIs must match
  exactly. An unrelated type at the same topic refuses the fetch and sends no field values.

```
GET myhost/probe/sr_rehydrate?type=urn:uuid:6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42:1
  error reply  application/yaml  {type: wrong type, message: myhost/probe serves urn:uuid:1d4e7b28-9c6a-4f3b-8e5d-2a9c7b6f4d13:2, not urn:uuid:6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42:1}
```

  The message names what serves the topic and what was asked for. Bases come first: an owner that
  declares `x-bases` answers a request for any of them, and its list joins with ` or `. A request
  with no `type=` is answered as it always was, so an older binding still gets the state, and a
  mirror built from the wrong schema reads values that don't fit.

## Liveliness

Each owner declares a Zenoh liveliness token at `<topic>/sr_alive/<zid>`, where `<zid>` is its
session's id. Mirrors subscribe to `<topic>/sr_alive/*`: a token appearing means the owner is
there (and which session it is), and a token disappearing means it's gone. A mirror that hasn't
finished a state fetch fetches again whenever a token appears.

Nothing else happens when an owner goes away: mirrors keep their values. There's no tombstone.

## Discovery: `sr_metadata`

```
GET myhost/probe/sr_metadata
  myhost/probe/sr_metadata   application/yaml
    topic: myhost/probe
    owner: "2f7bf96e534faf50816f615173be8ba8"
    type: "urn:uuid:6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42:1"
    bases: []
  myhost/probe/sr_metadata   x-spirisynq/done    (empty)
```

| To find | Query |
| --- | --- |
| every object | `**/sr_metadata` |
| every object of a type, or of a subtype | `**/sr_metadata/<type>` |
| the schema of every object of a type | `**/sr_type_schema/<type>` |
| the owners that are alive | a liveliness query on `**/sr_alive/*` |
| any of these under a prefix | `<prefix>/**/…` in place of `**/…` |

Each object answers on its own key, so the replies say which object each came from. Queries must
turn consolidation off, and target every queryable (`QueryTarget::All`).

## Schemas: `sr_object_schema`

`<topic>/sr_object_schema` and every `<topic>/sr_type_schema/<type>` answer with the type's
schema as YAML, then a done reply. For `Probe`:

```yaml
"$schema": "https://json-schema.org/draft/2020-12/schema"
x-spirisynq-schema: 3
"$id": "urn:uuid:6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42:1"
title: Probe
type: object
description: A probe.
properties:
  speed:
    type: number
    description: metres per second
    default: 0.0
  blob:
    type: string
    contentEncoding: base64
    x-yaml-tag: "!!binary"
    default: ""
  gimbal:
    "$ref": "#/$defs/Gimbal"
x-remote-methods:
  add:
    description: Add two numbers.
    parameters:
      type: object
      properties:
        a:
          type: integer
        b:
          type: integer
          default: 0
      required:
        - a
      additionalProperties: false
    returns:
      type: integer
  fail:
    parameters:
      type: object
      properties: {}
      required: []
      additionalProperties: false
    returns:
      type: "null"
"$defs":
  Gimbal:
    title: Gimbal
    type: object
    x-yaml-tag: "!Gimbal"
    x-sync: fields
    description: A gimbal.
    properties:
      pitch:
        type: number
        default: 0.0
```

SpiriSynq's own keywords:

| Keyword | Where | Meaning |
| --- | --- | --- |
| `x-spirisynq-schema` | root | The schema format's version: `3`. (0.x wrote `2`.) |
| `x-bases` | root | The `$id`s of the type's syncable base types. |
| `x-remote-methods` | root | One entry per remote method: `parameters` (a JSON Schema for its arguments), `returns` (each reply's schema), and `description`. |
| `x-key` | a remote method | The method's key template, if it isn't the method's name. |
| `x-generator` | a remote method | It replies any number of times; without it, exactly once. |
| `x-unguarded` | a remote method | Its key has no `@`: `<topic>/<method>`, which every matching wildcard reaches. |
| `x-wasm` | root | The type's WASM code (see [Code](#code-sr-code)). |
| `x-sync: fields` | a `$defs` entry | A `SubSyncableDataclass`: each of its fields has its own key. |
| `x-yaml-tag` | a value or `$defs` entry | The tag the value travels with. |
| `x-link` | a value | The `$id` a link's target must be, or list in its `x-bases`. |
| `x-key-type: integer` | an `object` | Its mapping's keys are integers on the wire. |
| `x-skip-rehydrate` | a property | Left out of the full state. |
| `x-priority` | a property | Its QoS preset, if it isn't `data`: `real_time`, `interactive_high`, `interactive_low`, `data_high`, `data_low` or `background`. |
| `x-reliable` | a property | It's sent reliably. |
| `x-ignore-incoming` | a property | Only its owner's writes to it apply: the other processes ignore the rest. |
| `x-lazy` | a property | Its owner publishes it only while someone listens. |
| `x-python-type` | a value | The Python class of a value the schema can't otherwise describe; for display only. |

A property whose name begins with `@` is an on-demand field. Code longer than 16 KiB is left out
of the served schema, and fetched by hash.

## Remote calls

A call is a Zenoh query on the method's key: `<topic>/@<method>`, or `<topic>/@` and its key
template filled in. Zenoh's wildcards never match a chunk that starts with `@`, so a query reaches a
method only when it writes the method's key out. A method with `x-unguarded` has no `@`: it answers
on `<topic>/<method>` every query that matches that key, `**` included; for one with a key
template, the template's part is still written out.

- **Arguments** not in the key template are one YAML mapping in the query's payload, by name.
  Selector parameters aren't used by SpiriSynq, and are left to the caller (a raw method can read
  them, for example for an auth token).
- **Replies.** Each value is one `application/yaml` reply on the method's key. A plain method
  sends one; a generator, one per yielded value. A successful answer always ends with a reply
  of encoding `x-spirisynq/done` and an empty payload. An answer that ends without it was cut
  short: the call timed out, or the owner went away.
- **Errors** are a Zenoh error reply, whose payload is `{type: <exception type>, message: <text>}`
  as YAML. An error ends the call; no done reply follows.
- **Consolidation** must be off, or Zenoh keeps only the last reply.

```
GET myhost/probe/@add        payload: {a: 2, b: 40}
  myhost/probe/@add  application/yaml  42
  myhost/probe/@add  x-spirisynq/done  (empty)

GET myhost/probe/@fail       payload: {}
  error reply       application/yaml  {type: ValueError, message: nope}
```

The built-in queries above (`sr_rehydrate`, `sr_metadata`, `sr_object_schema`) end with the done
reply too.

### Key templates

A method with `x-key: read/data/{path:**}` answers on `@read/data/…`, a key it fills from its
arguments. `x-key` leaves the `@` out; a template that starts with one is an error.
`{name}` is one chunk; `{name:**}` is the rest of the key, zero or more chunks, and comes last.
Each placeholder is a string argument, which goes in the key rather than in the payload. The
owner's queryable is declared with `*` and `**` in place of the placeholders.

Percent-encoding keeps placeholder values from acting as wildcards:

| Character | `%` | `*` | `$` | `?` | `#` | `/` (in a `{name}` value only) |
| --- | --- | --- | --- | --- | --- | --- |
| Escape | `%25` | `%2A` | `%24` | `%3F` | `%23` | `%2F` |

Decoding accepts exactly these escapes and no others, so each value has exactly one key, and an
access rule on `@read/data/secret` can't be sidestepped with `@read/data/%73ecret`. An empty chunk
is an error.

### Wildcards stand for the topic only

A query reaches a member (a remote method or a built-in query) when it ends with that member's
key written out, and the object's key for it matches. `**/@add` calls `add` on every object that
has one; `fleet/*/battery/@set_limit` calls `set_limit` on every battery under `fleet`. A query on
`**` or `myhost/**` reaches nothing: for a method, zenoh never even delivers it, because no
wildcard matches the `@` chunk. `**/@read` doesn't call `read(path="")` either, because `read`'s
placeholder isn't written out. Each owner answers on its own key.

(code-sr-code)=
## Code: `sr_code`

A type's WASM code is in its schema's `x-wasm`, one entry per piece of code, with a `hash`
(`sha256:<hex>`) of its source text or module bytes. A `source` longer than 16 KiB is left out of
the schema the owner serves. A mirror then fetches it from `<topic>/sr_code/<hex>`. The owner
answers with the code's bytes (encoding `zenoh/bytes`), then a done reply, or with a `LookupError`
if its type has no code with that hash. The mirror keeps the code only if its hash matches.

## Checklist

An owner of an object at `T`:

- [ ] Declare a publisher for its fields, and put each change on `T/<field key>`, with
  `SourceInfo`.
- [ ] Subscribe to its field keys, except those that ignore incoming writes; apply every put
  not from its own publisher, in arrival order, without putting it out again.
- [ ] Declare the liveliness token `T/sr_alive/<zid>`.
- [ ] Answer `T/sr_rehydrate`, `T/sr_metadata` and `T/sr_object_schema`, and the `<type>` mounts
  for the type and each base.
- [ ] Answer a state fetch that names a type (`sr_rehydrate?type=<id>`) when its identity
  matches the type or a base, ignoring PyPI and UUID versions. Otherwise answer with a
  `wrong type` error reply and send no field values.
- [ ] Answer each remote method on its key; end each successful answer with a done reply.
- [ ] If the type has code over 16 KiB, answer `T/sr_code/<hex>`.

A mirror of an object at `T`:

- [ ] Subscribe to its field keys and to `T/sr_alive/*`, **then** query
  `T/sr_rehydrate?type=<the $id it wants>`. Treat a refused fetch as bad data about the
  object, and keep any link that led there as a placeholder.
- [ ] Apply puts from every process, in arrival order; for a field that ignores incoming
  writes, only those from the owner's session.
- [ ] To write a field, put on its key; to call a method, query its key with consolidation off.
