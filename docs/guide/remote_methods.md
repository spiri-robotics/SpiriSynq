# Remote methods

A remote method always runs on the object's **owner**. Calling it on a mirror sends the call over
the network and returns the owner's result. Calling it on the owner runs it directly.

On the owner, a call takes its turn with the object's changes: it starts once the changes that
reached the owner before it have been applied. A caller that sets a field and then calls a method
finds that the method sees the new value. Calls don't wait for each other, though: a slow call
doesn't hold up the next.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Mark the method `@remote_method`:

```python
from SpiriSynq.remote_callables import remote_method


@dataclass
class Battery(SyncableObject):
    charge_limit_percent: int = 100

    @remote_method
    def set_charge_limit(self, percent: int) -> int:
        self.charge_limit_percent = max(50, min(percent, 100))
        return self.charge_limit_percent


mirror = Battery.from_topic("robot1/battery")
mirror.set_charge_limit(80)   # 80
```

`@remote_method` and `@remote_method()` are the same; use the call form to pass options.
:::

:::{tab-item} TypeScript
:sync: typescript

Add it with `.remote`. `params` and `returns` describe its arguments and result with `t`, as
fields are described, and `run` is the method:

```ts
export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({ charge_limit_percent: t.int().default(100) })
  .remote("set_charge_limit", {
    params: { percent: t.int() },
    returns: t.int(),
    run(self, { percent }) {
      self.charge_limit_percent = Math.max(50, Math.min(percent, 100));
      return self.charge_limit_percent;
    },
  });
```

```ts
const mirror = await Battery.mirror("robot1/battery");
await mirror.set_charge_limit({ percent: 80 });   // 80
```

A parameter is required unless it has a `.default`. A method with no `returns` returns nothing.
`run` can be `async`.
:::
::::

Remote methods are part of the type's schema, with their parameters and return type, so mirrors
in every language can call them. Arguments and return values must be types SpiriSynq can
serialize, unless the [hooks](#hooks-on-the-caller) or a
[raw remote method](#raw-remote-methods) encode them some other way.

A remote method answers on the key `<topic>/@<method name>`, unless you give it a
[key template](#methods-that-own-part-of-the-key-tree). Zenoh's wildcards never match a key chunk
that starts with `@`, so a call reaches a method only when it names the method: `**/@arm` calls
`arm` on every object that has one, but a query on `**` or `robot/**` calls nothing. Write the `@`
only when you call by key, as `synq topic call` does; SpiriSynq adds it to the method's own
key.

## Async

A call can be made without blocking the caller's event loop.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`as_async()` returns an awaitable:

```python
result = await mirror.set_charge_limit.as_async(80)
```
:::

:::{tab-item} TypeScript
:sync: typescript

Every call is: it returns a `Promise`, as above. Nothing in SpiriSynq for TypeScript blocks.
:::
::::

## Streaming results

A remote method can produce a stream of values, which the caller gets as the owner produces them.
Each value is one Zenoh reply.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

A remote method that yields streams its values to the caller, which gets an iterator:

```python
@remote_method
def count_down(self, start: int = 10):
    for i in range(start, -1, -1):
        yield i


for value in mirror.count_down(start=3):
    print(value)
```

On the owner, a plain `def` runs inline on the session's native driver thread or its configured
asyncio loop. A slow method holds up other objects and replies. An `async def` runs on the
configured loop or a background asyncio loop. Use nonblocking I/O there. See
[Where callbacks run](callbacks.md#where-callbacks-run).

**Synchronous handler limits**

A synchronous remote method has **100 ms** to return or yield each reply by default.
A late reply is discarded and the caller receives `RpcException` with kind `TimeoutError`.
Earlier replies and side effects remain. At **200 ms** the default policy requests a
`TimeoutError` in the handler thread. This can interrupt cleanup and cannot reliably
stop blocking I/O. The owner's [session settings](callbacks.md#where-callbacks-run)
also allow checking only at return or aborting the entire process. The caller's network
timeout is independent. Async methods are outside this watchdog.

On the caller, `as_async()` on a generator method returns an async iterator:

```python
async for value in mirror.count_down.as_async(start=3):
    print(value)
```
:::

:::{tab-item} TypeScript
:sync: typescript

Give `stream` in place of `returns`, and make `run` a generator, plain or `async`. The caller
gets an async iterable:

```ts
.remote("count_down", {
  params: { start: t.int().default(10) },
  stream: t.int(),
  *run(self, { start }) {
    for (let i = start; i >= 0; i--) yield i;
  },
})
```

```ts
for await (const value of mirror.count_down({ start: 3 })) {
  console.log(value);
}
```
:::
::::

## Errors and timeouts

An error raised by the method on the owner is raised on the caller, carrying the original error's
type and message. A call that gets no reply in time fails with a timeout. The timeout is set on the
method; without one, the session's default applies.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The owner's exception is raised on the caller as `RpcException`. A timeout raises
`TimeoutError`. The method's timeout is in seconds:

```python
@remote_method(timeout=30)
def calibrate(self) -> float:
    ...
```
:::

:::{tab-item} TypeScript
:sync: typescript

The call's promise rejects with an `RpcError`, whose `kind` is the original error's type, such as
`ValueError` from a Python owner or `RangeError` from a TypeScript one. A timeout rejects with
SpiriSynq's `TimeoutError`. The method's timeout is in milliseconds, and the session's default,
`callTimeout` in `synq.open`, is 10 seconds:

```ts
.remote("calibrate", {
  returns: t.float(),
  timeout: 30_000,
  async run(self) {
    // ...
  },
})
```
:::
::::

## Methods that own part of the key tree

Some objects serve keys that nobody can list in advance. A file server, for example, serves every
file under its root. Give the method a key template, and the part of the key after the fixed
part becomes one of its arguments:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from collections.abc import Iterator
from pathlib import Path


@dataclass
class FileTree(SyncableObject):
    synq_type_id = "3c8e1f2a-7d4b-4a9e-b1c6-5f0d2e8a9b47:1"
    root: str = "."
    root_ignore_incoming = True

    @remote_method(key="read/data/{path:**}")
    def read(self, path: str, start: int = 0) -> Iterator[bytes]:
        with open(Path(self.root) / path, "rb") as f:
            f.seek(start)
            while chunk := f.read(1024 * 1024):
                yield chunk

    @remote_method(key="read/list/{path:**}")
    def list(self, path: str) -> list[str]:
        return [p.name for p in (Path(self.root) / path).iterdir()]

    @remote_method(key="write/data/{path:**}")
    def write(self, path: str, offset: int, data: bytes) -> None:
        with open(Path(self.root) / path, "r+b") as f:
            f.seek(offset)
            f.write(data)
```

```python
files = FileTree.from_topic("robot1/files")
files.list("logs")                    # get on robot1/files/@read/list/logs
for chunk in files.read("logs/today.txt"):
    ...                               # get on robot1/files/@read/data/logs/today.txt
```
:::

:::{tab-item} TypeScript
:sync: typescript

`openFile`, `listDir` and `writeAt` are the page's own, over the browser's file system:

```ts
const CHUNK = 1024 * 1024;

export const FileTree = synq
  .type("FileTree", { id: "f4b2d8e6-1a3c-4e5f-9b7d-2c8a0e6f4d13:1" })
  .fields({ root: t.str().default(".").ignoreIncoming() })
  .remote("read", {
    key: "read/data/{path:**}",
    params: { path: t.str(), start: t.int().default(0) },
    stream: t.bytes(),
    async *run(self, { path, start }) {
      const file = await openFile(self.root, path);
      for (let at = start; at < file.size; at += CHUNK) {
        yield new Uint8Array(await file.slice(at, at + CHUNK).arrayBuffer());
      }
    },
  })
  .remote("list", {
    key: "read/list/{path:**}",
    params: { path: t.str() },
    returns: t.list(t.str()),
    run(self, { path }) {
      return listDir(self.root, path);
    },
  })
  .remote("write", {
    key: "write/data/{path:**}",
    params: { path: t.str(), offset: t.int(), data: t.bytes() },
    run(self, { path, offset, data }) {
      return writeAt(self.root, path, offset, data);
    },
  });
```

```ts
const files = await FileTree.mirror("robot1/files");
await files.list({ path: "logs" });   // get on robot1/files/@read/list/logs
for await (const chunk of files.read({ path: "logs/today.txt" })) {
  // get on robot1/files/@read/data/logs/today.txt
}
```
:::
::::

You call the method as usual; SpiriSynq builds the key, starting the template with `@`. On the
owner, the method answers every key the template matches.

Why put the path in the key and not in an argument? Because Zenoh's access control works on keys.
With the path in the key, the router's ACL can do the permission checks for you:

- allow `robot1/files/@read/**` for the ground station, and `robot1/files/@write/**` only for the
  maintenance laptop;
- allow `robot1/files/@read/list/**` to everyone, so anyone can browse, but
  `robot1/files/@read/data/logs/**` only to some.

That's why the operations above are grouped by what they do (`read/…`, `write/…`) before the path:
one ACL rule can then cover a whole group.

### Templates

A template is the key after the topic, with placeholders in braces:

| Placeholder | Matches |
| --- | --- |
| `{name}` | Exactly one key chunk, for example `alice` |
| `{name:**}` | The rest of the key, any number of chunks, including none |

`{name:**}` must be the last thing in the template. Each placeholder is a string parameter of the
method with the same name. Other parameters are sent as usual. For example, a method with the
template `execute/{user}/{command:**}` that runs a command as a given user:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
@remote_method(key="execute/{user}/{command:**}")
def run(self, user: str, command: str, args: list[str]) -> int:
    ...
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.remote("run", {
  key: "execute/{user}/{command:**}",
  params: { user: t.str(), command: t.str(), args: t.list(t.str()) },
  returns: t.int(),
  async run(self, { user, command, args }) {
    // ...
  },
})
```
:::
::::

Calling `run` with the user `alice`, the command `usr/bin/uptime` and no arguments is a call on
`<topic>/execute/alice/usr/bin/uptime`.

`{path:**}` matching no chunks gives an empty `path`: in the file server, that's the root.

### Characters that can't go in a key

A value can contain characters Zenoh doesn't allow in a key: `*`, `$`, `?` and `#`. SpiriSynq
percent-encodes them, and `%` itself, when it builds the key, and decodes them before calling the
method. The method always sees the original string. A value with an empty chunk, such as
`"logs//today.txt"`, a leading `/` or a trailing `/`, can't be made into a key: the call fails on
the caller, and nothing is sent.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The call raises `ValueError`.
:::

:::{tab-item} TypeScript
:sync: typescript

The call rejects with a `RangeError`.
:::
::::

Keep this in mind when you write ACL rules: a file named `a*b` is the key chunk `a%2Ab`.

### Overlapping keys

No two members of a type may answer the same key. `read/{path:**}` and `read/list/{path:**}`
overlap, and so do `read/{path:**}` and a field called `read`, because `**` also matches no
chunks. A method `frame` and an on-demand field `@frame` overlap too: both are `<topic>/@frame`.
A type with overlapping keys is refused when it's declared.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The class definition raises `TypeError`.
:::

:::{tab-item} TypeScript
:sync: typescript

The step that adds the overlapping member throws a `TypeError`.
:::
::::

### Large payloads

A call carries one payload each way, in one go. To send a large file, call `write` once per
chunk, with its offset. Each call returns when the owner has written the chunk, so a writer can't
get ahead of the owner. To receive a large file, stream it, as `read` does above.

## Seeing the incoming query

A remote method can ask for the incoming query, with its parameters and attachment. On a call from
the network it gets the query; on a call from the owner itself, it gets nothing. The query isn't
part of the method's signature for callers, or of the schema.

Use it for authorization, or anything else that depends on how the call arrived. Here `move` only
obeys callers that send a valid token:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Add a parameter annotated `Query`. It is `None` on a call from the owner itself:

```python
from SpiriSynq.remote_callables import Query


@dataclass
class Robot(SyncableObject):
    @remote_method
    def move(self, x: float, y: float, query: Query | None) -> bool:
        if query is not None and not self._auth.check(query.parameters.get("token")):
            raise PermissionError("unauthorized")
        return self._actuator.go(x, y)
```
:::

:::{tab-item} TypeScript
:sync: typescript

`run` gets it as its third argument, `null` on a call from the owner itself:

```ts
.remote("move", {
  params: { x: t.float(), y: t.float() },
  returns: t.bool(),
  run(self, { x, y }, query) {
    if (query !== null && !auth.check(query.parameters.get("token"))) {
      throw new Error("unauthorized");
    }
    return actuator.go(x, y);
  },
})
```
:::
::::

The query is SpiriSynq's own type, one of its [escape hatches](objects.md#escape-hatches).

## Hooks on the caller

Two hooks run on the process that makes the call, around it:

| Hook | Gets | Does |
| --- | --- | --- |
| `before_call` | A *call*, and the arguments | Checks the arguments, and sends the call |
| `after_call` | The stream of *replies* | Decodes them, and produces what the caller gets |

Both are optional: without `before_call`, SpiriSynq sends the arguments the usual way; without
`after_call`, it decodes each reply the usual way.

A call to a Zenoh queryable gets back a stream of replies, not one value,
so `after_call` reads replies as they arrive and produces results. It doesn't have to produce one
result per reply. It can join several replies into one result, or split one into several.

Each hook can take the usual path, or work with the raw Zenoh data: `before_call` can send the
arguments encoded the usual way, or a payload, parameters, encoding and attachment of its own;
`after_call` can decode each reply the usual way, or read its payload (bytes), encoding and
attachment.

The hooks only run for calls that cross the network: calling the method on the owner itself runs
it directly and skips them. A mirror without the hooks, such as one in another language that
doesn't have the type's code, sends and decodes the call the usual way, unless the hooks are
written in [WASM](wasm.md).

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

The hooks are decorated `@m.before_call` and `@m.after_call`, where `m` is the remote method, and
each is a method with the same name as it. A synchronous `before_call` uses
`call.send_args_sync(args)` or `call.send_sync(payload, ...)` directly. An async
`before_call` awaits the corresponding methods below. The `after_call` hook is an
async generator yielding the caller's results.

| Hook | Usual path | Raw |
| --- | --- | --- |
| `before_call` | `await call.send_args(args)` encodes a dict of arguments the usual way | `await call.send(payload=..., parameters=..., encoding=..., attachment=...)` |
| `after_call` | `reply.decode()` decodes the payload the usual way | `reply.payload` (bytes), `reply.encoding`, `reply.attachment` |

A blocking caller runs synchronous hooks directly. Async hooks run on the calling thread
unless it already runs an event loop. In that case, use `as_async()` to keep the loop free.
:::

:::{tab-item} TypeScript
:sync: typescript

The hooks are `beforeCall` and `afterCall`, beside `run`. `beforeCall` is an `async` function;
`afterCall` is an async generator, yielding the caller's results.

| Hook | Usual path | Raw |
| --- | --- | --- |
| `beforeCall` | `await call.sendArgs(args)` encodes the arguments the usual way | `await call.send({ payload, parameters, encoding, attachment })` |
| `afterCall` | `reply.decode()` decodes the payload the usual way | `reply.payload` (a `Uint8Array`), `reply.encoding`, `reply.attachment` |
:::
::::

### Example

The battery's owner keeps a history of its voltage. A dashboard asks for the last few minutes of
it:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
from collections.abc import AsyncIterator
from dataclasses import dataclass, field

from SpiriSynq.remote_callables import Call, Reply


@dataclass
class Battery(SyncableObject):
    synq_skip_sync = SyncableObject.synq_skip_sync | {"history"}
    history: list[float] = field(default_factory=list)  # owner-only: not synced

    @remote_method
    def voltage_history(self, minutes: int) -> list[float]:
        return self.history[-minutes * 60:]

    @voltage_history.before_call
    async def voltage_history(self, call: Call, minutes: int) -> None:
        if not 1 <= minutes <= 60:
            raise ValueError("minutes must be between 1 and 60")
        await call.send_args({"minutes": minutes})

    @voltage_history.after_call
    async def voltage_history(self, replies: AsyncIterator[Reply]) -> AsyncIterator[list[float]]:
        async for reply in replies:
            yield [round(v, 2) for v in reply.decode()]
```

```python
mirror.voltage_history(minutes=5)    # [12.31, 12.3, 12.3, ...]
mirror.voltage_history(minutes=600)  # ValueError, raised on the mirror; nothing is sent
```

An error reply is raised as `RpcException` from `after_call`'s `async for`. A `before_call` that
returns without sending, or an `after_call` that yields no result or several for a method that
returns one value, raises `RuntimeError`.
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    history: t.list(t.float()).skipSync(),   // owner-only: not synced
  })
  .remote("voltage_history", {
    params: { minutes: t.int() },
    returns: t.list(t.float()),
    run(self, { minutes }) {
      return self.history.slice(-minutes * 60);
    },
    async beforeCall(self, call, { minutes }) {
      if (minutes < 1 || minutes > 60) {
        throw new RangeError("minutes must be between 1 and 60");
      }
      await call.sendArgs({ minutes });
    },
    async *afterCall(self, replies) {
      for await (const reply of replies) {
        yield (reply.decode() as number[]).map((v) => Math.round(v * 100) / 100);
      }
    },
  });
```

```ts
await mirror.voltage_history({ minutes: 5 });    // [12.31, 12.3, 12.3, ...]
await mirror.voltage_history({ minutes: 600 });  // RangeError, on the mirror; nothing is sent
```

An error reply is thrown as `RpcError` from `afterCall`'s `for await`. A `beforeCall` that
returns without sending, or an `afterCall` that yields no result or several for a method that
returns one value, rejects the call with an `Error`.
:::
::::

- `before_call` gets a call and the same arguments as the remote method. It sends the call
  exactly once, and returns nothing. If it fails, the call isn't sent: here a dashboard that asks
  for 600 minutes gets the error at once, without a round trip to the robot. If it returns without
  sending, the call fails.
- `after_call` gets the successful replies, in the order they arrive. An error reply is raised from
  the stream; the hook can catch it, or let it reach the caller. For a method that returns one
  value, the caller gets the one result the hook produces; producing none, or more than one, is an
  error. For a streaming method, the caller gets every result it produces.

## Raw remote methods

When a method needs control over its own wire format on the owner's side, make it a raw remote
method. It runs on the owner like any remote method, but it gets the incoming Zenoh query, and
produces the replies itself.

A camera's hardware encoder produces JPEG frames, with the capture time in a header of its own.
`snapshot` sends a frame on as the hardware made it, without decoding it, in chunks of 64 KiB as
the encoder hands them over, with the capture time in the first chunk's attachment. Each mirror
joins the chunks back into one `Snapshot`:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
import struct
from collections.abc import AsyncIterator

from SpiriSynq.remote_callables import Query, Reply, remote_method_raw


@dataclass(frozen=True)
class Snapshot:
    taken_at: float
    jpeg: bytes


@dataclass
class Camera(SyncableObject):
    @remote_method_raw
    async def snapshot(self, query: Query, quality: int = 90) -> AsyncIterator[Reply]:
        frame = await self._device.capture(quality)
        attachment = struct.pack("<d", frame.taken_at)
        async for chunk in frame.chunks(64 * 1024):
            yield Reply(chunk, encoding="image/jpeg", attachment=attachment)
            attachment = None

    @snapshot.after_call
    async def snapshot(self, replies: AsyncIterator[Reply]) -> AsyncIterator[Snapshot]:
        import struct
        taken_at, jpeg = None, b""
        async for reply in replies:
            if reply.attachment:
                (taken_at,) = struct.unpack("<d", reply.attachment)
            jpeg += reply.payload
        yield Snapshot(taken_at, jpeg)
```

```python
mirror.snapshot(quality=75)   # Snapshot(taken_at=1762890000.12, jpeg=b'\xff\xd8...')
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
import { Reply, synq, t } from "spirisynq";

export const Snapshot = synq
  .struct("Snapshot", { id: "2b4d6f8a-1c3e-4a5b-8d7f-9e1a3c5b7d46:1" })
  .fields({ taken_at: t.float(), jpeg: t.bytes() })
  .frozen();

export const Camera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .remoteRaw("snapshot", {
    params: { quality: t.int().default(90) },
    returns: Snapshot,
    async *run(self, query, { quality }) {
      const frame = await device.capture(quality);
      const header = new DataView(new ArrayBuffer(8));
      header.setFloat64(0, frame.taken_at, true);
      let attachment: Uint8Array | undefined = new Uint8Array(header.buffer);
      for await (const chunk of frame.chunks(64 * 1024)) {
        yield new Reply(chunk, { encoding: "image/jpeg", attachment });
        attachment = undefined;
      }
    },
    async *afterCall(self, replies) {
      let taken_at = 0;
      const parts: BlobPart[] = [];
      for await (const reply of replies) {
        if (reply.attachment) {
          taken_at = new DataView(reply.attachment.buffer).getFloat64(0, true);
        }
        parts.push(reply.payload);
      }
      yield { taken_at, jpeg: new Uint8Array(await new Blob(parts).arrayBuffer()) };
    },
  });
```

```ts
await mirror.snapshot({ quality: 75 });   // { taken_at: 1762890000.12, jpeg: Uint8Array [...] }
```
:::
::::

1. The mirror calls `snapshot` like any remote method. SpiriSynq sends the query, encoding the
   arguments the usual way.
1. On the owner, `snapshot` gets the raw query, does whatever it needs to, and produces its replies.
1. On the mirror, `after_call` reads the raw replies and produces the result.

### Custom data in both directions

The caller's side can be custom too. A raw remote method's `before_call` sends whatever the owner's
side expects, and the owner reads it from the query. The two are written together, on the same
type, so they always agree.

The file server's `write`, sending each chunk compressed, with its offset in the attachment:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
import asyncio
import struct
import zlib


@dataclass
class FileTree(SyncableObject):
    @remote_method_raw(key="write/data/{path:**}")
    async def write(self, query: Query, path: str) -> AsyncIterator[Reply]:
        (offset,) = struct.unpack("<Q", query.attachment)
        def write_chunk():
            with open(Path(self.root) / path, "r+b") as f:
                f.seek(offset)
                f.write(zlib.decompress(query.payload))

        await asyncio.to_thread(write_chunk)
        yield Reply.encode(None)

    @write.before_call
    async def write(self, call: Call, path: str, offset: int, data: bytes) -> None:
        await call.send(
            payload=zlib.compress(data),
            encoding="application/zlib",
            attachment=struct.pack("<Q", offset),
        )
```

```python
files.write("logs/today.txt", 0, chunk)
```
:::

:::{tab-item} TypeScript
:sync: typescript

`deflate` and `inflate` are the page's own, over the browser's `CompressionStream`:

```ts
.remoteRaw("write", {
  key: "write/data/{path:**}",
  params: { path: t.str(), offset: t.int(), data: t.bytes() },
  async *run(self, query, { path }) {
    const offset = new DataView(query.attachment!.buffer).getBigUint64(0, true);
    await writeAt(self.root, path, Number(offset), await inflate(query.payload));
    yield Reply.encode(null);
  },
  async beforeCall(self, call, { path, offset, data }) {
    const header = new DataView(new ArrayBuffer(8));
    header.setBigUint64(0, BigInt(offset), true);
    await call.send({
      payload: await deflate(data),
      encoding: "application/zlib",
      attachment: new Uint8Array(header.buffer),
    });
  },
})
```

```ts
await files.write({ path: "logs/today.txt", offset: 0, data: chunk });
```

With a `beforeCall`, `params` are what callers send to `beforeCall`, and `run` gets only the
placeholders in its key template.
:::
::::

Callers see `before_call`'s parameters: `path`, `offset` and `data`. `path` still comes from the
key template, so ACL rules on `write/data/**` still apply per file.

How a raw remote method behaves:

- It produces replies, each sent as one Zenoh reply: bytes as they are, with an encoding and
  attachment, or a value encoded the usual way. If it fails, SpiriSynq sends the error as an error
  reply. When it finishes, the call is finished.
- It gets the query, then the method's parameters, as callers see them and as the schema records
  them. SpiriSynq decodes them from the query the usual way, or from the key for placeholders in
  a key template, and passes them in.
- With a `before_call`, callers see `before_call`'s parameters instead, and the schema records
  those. Then the method declares only the placeholders in its key template, and reads the rest
  from the query itself.
- The schema records the type callers get as `after_call`'s result type, or, without an
  `after_call`, as any value.
- It takes the same options as any remote method, such as a key template and a timeout, and the
  same hooks.

A raw remote method runs only on the owner. Calling it on the owner itself is an error, since
there's no query. Give the logic a plain method of its own if the owner needs it too.

A caller without the method's `after_call`, such as one in another language, gets each reply as a
value if it's YAML (what encoding a value the usual way sends), and as its payload, in bytes, if
it isn't.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Use `@remote_method_raw` with the same options as `@remote_method`. The first parameter
after `self` is the `Query`. A quick synchronous method can return one `Reply` directly.

```python
@remote_method_raw
def length(self, query: Query) -> Reply:
    return Reply.encode(len(query.payload))

@length.before_call
def length(self, call: Call, data: bytes) -> None:
    call.send_sync(data)
```

By default, `query.payload` is `bytes` when present. Use `buffer=True` to receive a read-only
`memoryview` instead. A contiguous payload shares Zenoh's storage. SpiriSynq joins fragments
once when a single view needs them. The view and its slices keep the storage alive after
the call returns. Use `bytes(query.payload)` for a separate copy or to call bytes methods
such as `decode()`. Attachments and replies still use bytes.

For example, a file owner with an open descriptor can write a block directly on systems
with `os.pwrite`. The caller gets the actual count so it can handle a short write.

```python
@remote_method_raw(buffer=True)
def write_at(self, query: Query) -> Reply:
    offset = int.from_bytes(query.attachment, "big")
    return Reply.encode(os.pwrite(self.fd, query.payload, offset))

@write_at.before_call
def write_at(self, call: Call, block: bytes, offset: int) -> None:
    call.send_sync(block, attachment=offset.to_bytes(8, "big"))
```

A synchronous write holds the delivery thread and is subject to the session's handler
limits. For potentially slow storage, use an async generator and await
`asyncio.to_thread(os.pwrite, self.fd, query.payload, offset)`.

For a sustained stream, use an async generator annotated `AsyncIterator[Reply]` with
`generator=True`. Await nonblocking operations between chunks. Yielding a reply alone
doesn't give other tasks a turn. A synchronous generator annotated `Iterator[Reply]`
holds the delivery thread until it finishes.

`Reply(payload, encoding=..., attachment=...)` sends bytes as they are. `Reply.encode(value)`
encodes a value the usual way. Calling a raw method directly on the owner raises `TypeError`.
:::

:::{tab-item} TypeScript
:sync: typescript

A raw remote method is added with `.remoteRaw`, which takes the same options as `.remote`. Its
`run` is an async generator:

- Each `Reply` it yields is one Zenoh reply: `new Reply(payload, { encoding, attachment })` sends
  bytes as they are, and `Reply.encode(value)` encodes a value the usual way.
- It gets `self`, the `Query`, then the arguments.
- `returns` is the type callers get from `afterCall`.
- Calling it on the owner itself rejects with a `TypeError`.
:::
::::

## Chaining calls

:::{admonition} Not in 1.0.0rc1
:class: warning

Chaining isn't in 1.0.0rc1. In Python, `.pipe()` raises `NotImplementedError`. In TypeScript a
pending call has no `pipe` member, so this section's TypeScript examples don't compile. Call the
method, wait for its result, then call the methods of the object it returns. This section describes
chaining as it will be.
:::

A remote method can return a syncable object:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
@dataclass
class Robot(SyncableObject):
    @remote_method
    def get_camera(self, name: str) -> Camera:
        return self.cameras[name]
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.remote("get_camera", {
  params: { name: t.str() },
  returns: t.link(Camera),
  run(self, { name }) {
    return self.cameras[name];
  },
})
```
:::
::::

Called the usual way, it waits for the owner's reply, then fetches the camera's state, and gives
you a mirror: two round trips before you can use it.

To call methods on the result without waiting for it, *pipe* the call. This line is one round
trip to the robot, not three (call `get_camera`, fetch the camera's state, call `snapshot`):

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
snap = robot.get_camera.pipe("front").snapshot(quality=75)
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
const snap = await robot.get_camera.pipe({ name: "front" }).snapshot({ quality: 75 });
```
:::
::::

That matters on a slow link. Over a radio with 100 ms of latency, the chain takes about 100 ms
instead of 300 ms.

### How it works

Piping works on a remote method whose return type is a syncable type. It sends the call and
returns a *pending link* at once, without waiting for the reply. A pending link is a link whose
topic isn't known yet; like any link, it stands in for the object (see
[Objects, mirrors and links are interchangeable](nested_objects.md#objects-mirrors-and-links-are-interchangeable)).
What you do with it is sent to the owner right behind the call, without waiting for the reply:

- **Calling a remote method on it** adds that call to the chain. Called the usual way, the method
  waits for its result as any call does. Piped, it returns another pending link, and you can keep
  going.
- **Reading a field on it** asks the owner for the object's state in the same round trip. The read
  waits until the state arrives, and from then on the pending link is an ordinary mirror.
- **Waiting for it** gives you the mirror.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`.pipe(...)` pipes a call: `robot.get_rig.pipe().get_camera.pipe("front").snapshot()`. Reading a
field on a pending link blocks; `await link` waits for it without blocking.
:::

:::{tab-item} TypeScript
:sync: typescript

`.pipe(...)` pipes a call:
`robot.get_rig.pipe().get_camera.pipe({ name: "front" }).snapshot()`. A pending link has its
remote methods, but not its fields: `await link.resolve()` asks for the state, in the same round
trip, and gives you the mirror.
:::
::::

The owner runs `get_camera`, and then runs the next call in the chain on the object it got back.
Only the last call's replies come back to the caller.

The call is sent as soon as you make it, whether or not you use the result. So piping a `spawn`
method starts the process even if you drop the pending link it returns.

### When the object lives somewhere else

A method can return a link to an object another process owns. The owner then makes the rest of
the chain's calls itself, as a caller of that object, and passes the replies back. The caller
still waits only one round trip.

Those calls go out under the owner's Zenoh identity, so the router's ACLs check the owner, not the
original caller. If the owner can't reach the object, because no process answers or its ACL
doesn't allow the call, it hands the chain back: the caller gets the object's topic, and makes the
rest of the calls itself. That costs one more round trip, and isn't an error.

### Hooks and errors in a chain

Every hook runs on the caller, as in an ordinary call:

- each call's `before_call` runs when you make the call, before anything is sent;
- the last call's `after_call` gets the replies;
- calls in the middle of the chain return objects, and their replies never come back to the
  caller, so their `after_call` doesn't run.

The caller finds each object's hooks through the schema: the method's return type says what type
the pending link will be.

An error at any step is raised where you use the result, naming the call that failed. Calls after
a failed step aren't run.

Only an object can be called through. A method that returns a plain value, and a
[raw remote method](#raw-remote-methods), end the chain.
