# Writing code in WASM

Everything on the previous pages, from properties to callbacks, is plain code in the language that
declared the type, and runs only in processes in that language that have the type's code. The
battery's ground station is written in Rust, and its dashboard in JavaScript: they have the
`Battery` type's schema, but not its code.

WASM fixes that. Mark a property, method, callback or hook as WASM, and SpiriSynq ships its code
with the type:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

Put a `@wasm` decorator directly under the others:

```python
from SpiriSynq import wasm

@dataclass
class Battery(SyncableObject):
    charge_mah: float = 0.0
    capacity_mah: float = 5000.0

    @property
    @wasm.python
    def percent(self) -> float:
        return 100 * self.charge_mah / self.capacity_mah
```
:::

:::{tab-item} TypeScript
:sync: typescript

Wrap the function in `wasm.js`. A WASM property or method is in the type's schema, so it also
says what it returns:

```ts
import { synq, t, wasm } from "spirisynq";

export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    charge_mah: t.float(),
    capacity_mah: t.float().default(5000),
  })
  .property(
    "percent",
    t.float(),
    wasm.js((self) => (100 * self.charge_mah) / self.capacity_mah),
  );
```

`wasm.js` ships the function's own source, which runs in the bundled JavaScript interpreter.
:::
::::

Now the JavaScript dashboard reads `percent` the same way a Python script does, and gets the same
number.

The code runs in WebAssembly, with [Extism](https://extism.org), in every process, including the
ones in the language that declared it. It can be written in several languages; see
[Choosing a language](#choosing-a-language).

## What WASM gives you

What you gain depends only on where the code runs (see
[the table in the overview](../overview.md#the-pieces)):

- **Code that runs on mirrors, or wherever it's used, goes in the type's schema.** Every mirror
  gets it with the type and runs it, in any language. That's what `percent` above shows: the
  JavaScript dashboard reads it without anyone writing it in JavaScript. The same goes for
  `before_call` and `after_call`, `before_send` and `after_receive`, and mirror callbacks, so a
  dashboard in any language checks arguments, decodes fields and smooths values the way a mirror
  in the type's own language does.
- **Code that runs only on the owner never goes in the schema.** Mirrors don't need it. Writing it
  in WASM makes the owner portable instead: an owner rewritten in another language runs the same
  code.

### A portable owner

:::{admonition} Not in 1.0.0rc1
:class: warning

WASM code that runs on the owner, remote methods and owner callbacks, isn't in 1.0.0rc1: a
Python class with any raises `NotImplementedError` when it's defined. WASM properties and
methods, mirror callbacks, field hooks and call hooks work.
:::

Callers can't tell whether a remote method is WASM. The difference is on the owner's side:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
    @remote_method
    @wasm.python
    def set_charge_limit(self, percent: int) -> int:
        self.charge_limit_percent = max(50, min(percent, 100))
        return self.charge_limit_percent
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.remote(
  "set_charge_limit",
  { params: { percent: t.int() }, returns: t.int() },
  wasm.js((self, { percent }) => {
    self.charge_limit_percent = Math.max(50, Math.min(percent, 100));
    return self.charge_limit_percent;
  }),
)
```

The code is `.remote`'s third argument, as for `.method` and `.property`, not a `run` beside
`params`: TypeScript types its arguments from `params` only when it's an argument of its own.
:::
::::

Next year the battery monitor is going to be firmware written in Rust. A method written in plain
code would have to be rewritten for it; this one moves with the type.

A WASM method can only touch fields, not hardware. So `set_charge_limit` sets
`charge_limit_percent`, and the owner's own code reacts to that field changing (see
[Signals](callbacks.md#signals)). For the same reason, most
[raw remote methods](remote_methods.md#raw-remote-methods) stay plain code: they usually exist to
talk to hardware.

Use WASM on the owner for the logic that defines how the object behaves, such as rules, limits and
state changes, when it should outlive the language the owner is written in today.

## Rules for WASM code

- **`self` holds the object's fields, and nothing else.** WASM code can read and set the fields
  declared on the type, and read its WASM properties. It can't see anything else on the object,
  or call methods that aren't WASM.
- **It reaches the network only through fields.** Setting a field is the only effect WASM code
  has outside itself. Owner-side code that needs hardware or the network stays plain code, and
  reacts to the fields WASM code sets.
- **The function must stand alone.** SpiriSynq ships the function, not your module, so it can't
  use variables from around it. It can import only what the interpreter it runs in provides.
- **It always runs in WASM**, in every process, so it behaves the same everywhere.
- **It blocks.** WASM code runs off the event loop, so waiting inside it doesn't hold anything
  else up. See [Async](#async).
- Arguments and return values must be types SpiriSynq can serialize.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

SpiriSynq reads the function's source when the class is defined, and raises then if it uses
variables from around it.
:::

:::{tab-item} TypeScript
:sync: typescript

SpiriSynq can't tell from a function's source what it refers to, so a function that uses a
variable from around it, an import included, fails with a `ReferenceError` when it runs, in
every process. What ships is the JavaScript your build produced: compile for ES2020 or later, so
the compiler doesn't replace generators with helper functions the code can't reach. Minifying is
fine.
:::
::::

## Async

WASM code itself is never async: SpiriSynq runs it off the event loop, and it blocks while it
waits. So an `after_call` in WASM is a plain generator: each step waits for the next reply, and
each value it yields is a result for the caller. Lua and JavaScript write it with their own
generators: a coroutine in Lua, `function*` in JavaScript.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

You can still write a WASM method either way:

- **Written with `async def`**, a WASM method stays async to Python callers: calling it gives an
  awaitable, as for any `async def`. When the class is defined, SpiriSynq turns the body into its
  blocking form for WASM: `async def` becomes `def`, `async for` becomes `for`, and `await x`
  becomes `x`.
- **Written with `def`**, it's an ordinary blocking method to Python callers.

So the [hooks on the caller](remote_methods.md#hooks-on-the-caller) can be moved into WASM
unchanged:

```python
    @voltage_history.after_call
    @wasm.python
    async def voltage_history(self, replies: AsyncIterator[Reply]) -> AsyncIterator[list[float]]:
        async for reply in replies:
            yield [round(v, 2) for v in reply.decode()]
```

This is the same hook as on the remote methods page, with `@wasm.python` added. Written with
`def` and a plain `for`, it does the same thing.
:::

:::{tab-item} TypeScript
:sync: typescript

Write the WASM function in its blocking form, with `function*` and `for...of`, not `async`.
Callers in TypeScript still get a `Promise`, as for any call. The
[hook on the caller](remote_methods.md#hooks-on-the-caller) from the remote methods page, in
WASM:

```ts
afterCall: wasm.js(function* (self, replies) {
  for (const reply of replies) {
    yield (reply.decode() as number[]).map((v) => Math.round(v * 100) / 100);
  }
}),
```
:::
::::

## Choosing a language

SpiriSynq bundles every runtime below, so every process can run every WASM method, whatever
language the process itself is written in. Which of them you can *write* WASM code in depends on
the language you declare the type in.

| Code | Runs as | Start-up | Use it for |
| --- | --- | --- | --- |
| Python | Compiled if it can be, else MicroPython | Instant, or about 1 ms | Types declared in Python: most methods, written in the language the type is in. |
| Lua | Lua 5.4 | Milliseconds | Small scripts, for people who already write Lua. |
| JavaScript | QuickJS | Milliseconds | Types declared in TypeScript, and code shared with a JavaScript dashboard or web app. |
| WebAssembly text | WebAssembly | Instant | Tiny, hot methods, written instruction by instruction. |
| A compiled module | WebAssembly | Instant | Code written in a compiled language, such as Rust, Zig or C. |

All the interpreters together add less than 1 MiB, compressed, to SpiriSynq.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

| Decorator | Code |
| --- | --- |
| `@wasm.python` | Python, compiled with mamba or run in MicroPython; see [WASM in Python](../python/wasm.md). |
| `@wasm.lua` | Lua, as a string. |
| `@wasm.javascript` | JavaScript, as a string. |
| `@wasm.asm` | WebAssembly, written as Python; see [WASM in Python](../python/wasm.md). |
| `@wasm.wat` | WebAssembly text, as a string. |
| `@wasm.module` | A compiled module. |
:::

:::{tab-item} TypeScript
:sync: typescript

| Function | Code |
| --- | --- |
| `wasm.js(fn)` | A TypeScript or JavaScript function, shipped as its source: the default. |
| `wasm.javascript(source)` | JavaScript, as a string. |
| `wasm.lua(source)` | Lua, as a string. |
| `wasm.python(source)` | Python, as a string, run in MicroPython; see [What MicroPython has](../python/wasm.md#what-micropython-has). |
| `wasm.wat(source)` | WebAssembly text, as a string. |
| `wasm.module({ url, export })` | A compiled module. |

Each goes where `wasm.js` does.
:::
::::

## Lua and JavaScript

Lua and JavaScript code is a function's source. The source defines a function with the method's
name, and the type's declaration says what it takes and returns:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`@wasm.lua` and `@wasm.javascript` take the source as a string. They go on an empty method, whose
signature says what the function takes and returns:

```python
    @property
    @wasm.lua("""
        function percent(self)
          return 100 * self.charge_mah / self.capacity_mah
        end
    """)
    def percent(self) -> float: ...
```

For longer code, keep it in a file: `@wasm.lua(file="battery.lua")`. The path is relative to the
file that defines the class.
:::

:::{tab-item} TypeScript
:sync: typescript

`wasm.lua` and `wasm.javascript` take the source as a string, in place of `wasm.js`:

```ts
.property(
  "percent",
  t.float(),
  wasm.lua(`
    function percent(self)
      return 100 * self.charge_mah / self.capacity_mah
    end
  `),
)
```

For longer code, keep it in a file and import it as text, as Vite's `?raw` imports do.

A `wasm.js` function needs none of this: SpiriSynq names it, and passes it the arguments as one
object, as for plain code.
:::
::::

`self` is a table of the object's fields. The function's other parameters are the method's, in
order:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
    @wasm.lua("""
        function minutes_left(self, draw_a)
          return (self.charge_mah / 1000) / draw_a * 60
        end
    """)
    def minutes_left(self, draw_a: float) -> float: ...
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.method(
  "minutes_left",
  { params: { draw_a: t.float() }, returns: t.float() },
  wasm.lua(`
    function minutes_left(self, draw_a)
      return (self.charge_mah / 1000) / draw_a * 60
    end
  `),
)
```
:::
::::

Assigning to a field of `self` sets the field. Here is the mirror callback from
[Reacting to changes](callbacks.md#callbacks-on-mirrors), in Lua:

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
    @on_change.mirror("current_a")
    @wasm.lua("""
        function smooth_current(self, value)
          self.smoothed_current_a = 0.9 * self.smoothed_current_a + 0.1 * value
        end
    """)
    def smooth_current(self, value: float) -> None: ...
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.onMirror(
  "smooth_current",
  "current_a",
  wasm.lua(`
    function smooth_current(self, value)
      self.smoothed_current_a = 0.9 * self.smoothed_current_a + 0.1 * value
    end
  `),
)
```
:::
::::

How fields look in Lua:

| Schema type | Lua |
| --- | --- |
| integer | integer |
| number | float |
| boolean | boolean |
| string, bytes | string |
| null | `nil` |
| array | table, indexed from 1 |
| object, map | table |

JavaScript works the same way, with a JavaScript function. `self` is an object, an array is an
array, bytes are a `Uint8Array`, and an integer is a number, or a `BigInt` when it doesn't fit in
one exactly.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```python
    @property
    @wasm.javascript("""
        function percent(self) {
          return 100 * self.charge_mah / self.capacity_mah;
        }
    """)
    def percent(self) -> float: ...
```
:::

:::{tab-item} TypeScript
:sync: typescript

```ts
.property(
  "percent",
  t.float(),
  wasm.js((self) => (100 * self.charge_mah) / self.capacity_mah),
)
```
:::
::::

## Compiled modules

A compiled module runs a function from a WebAssembly module you compiled yourself.

A module compiled from Rust, Zig, Go, C or any language with an Extism PDK is an ordinary Extism
plugin. Its input is `self` and the arguments, as JSON matching the type's schema. It can also
call SpiriSynq's host functions to read or set a single field or argument by name, without
decoding the whole input: useful when `self` has a large bytes field.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`@wasm.module(file="battery.wasm", export="balance")` goes on an empty method, like the Lua and
JavaScript ones. The path is relative to the file that defines the class.
:::

:::{tab-item} TypeScript
:sync: typescript

`wasm.module({ url: new URL("./battery.wasm", import.meta.url), export: "balance" })` goes where
`wasm.js` does. SpiriSynq fetches the module once, before the first object of the type opens.
:::
::::

## How the code travels

Each WASM method is an entry in the type's schema. The entry names the *loader* that runs it, the
function to call, and the code itself:

| Loader | Code |
| --- | --- |
| `python` | Python source, for MicroPython |
| `lua` | Lua source |
| `javascript` | JavaScript source |
| `wat` | WebAssembly text |
| `wasm` | A compiled WebAssembly module, base64-encoded |

The loaders are built into SpiriSynq, so every process can run every entry.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

| Loader | Written with |
| --- | --- |
| `python` | `@wasm.micropython`, or `@wasm.python` when mamba can't compile it |
| `lua` | `@wasm.lua` |
| `javascript` | `@wasm.javascript` |
| `wat` | `@wasm.wat`, and `@wasm.asm` (translated to WebAssembly text when the class is defined) |
| `wasm` | `@wasm.module`; `@wasm.mamba`, and `@wasm.python` when mamba compiles it (compiled when the class is defined) |
:::

:::{tab-item} TypeScript
:sync: typescript

| Loader | Written with |
| --- | --- |
| `python` | `wasm.python` |
| `lua` | `wasm.lua` |
| `javascript` | `wasm.js`, wrapped so it gets its arguments as one object, and `wasm.javascript` |
| `wat` | `wasm.wat` |
| `wasm` | `wasm.module` |
:::
::::

Each entry is identified by a hash of its contents. Small code is included in the schema. Larger
code is fetched from the object's owner the first time a mirror needs it.

### Interpreter versions

SpiriSynq bundles one version of each interpreter, and newer releases of SpiriSynq bundle newer
ones. A method may run in a newer interpreter than the one it was written with. Code that depends
on the version checks it itself, and raises or adapts; for MicroPython, see
[Checking the version](../python/wasm.md#checking-the-version).
