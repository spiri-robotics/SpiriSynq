# Languages

SpiriSynq's languages come in two tiers:

- **Python and TypeScript are full languages.** Types are declared in either, and an object can
  be owned or mirrored from either. The [guide](guide/getting_started.md) covers both: each
  example has a tab per language.
- **Rust and C/C++ mirror.** They mirror objects whose types are declared in a full language.
  They read and set fields, follow changes, know whether the owner is there, and call remote
  methods. WASM code on a type runs the same way in each of them as anywhere else. Declaring types
  in them comes later.

Every language uses the same Rust core. They all speak the same protocol and read the same
schemas, so an object can be mirrored from any of them, whichever language declared its type, and
a mirror behaves the same in each.

A type is declared once, in one language: that declaration is its only source of truth. Every
other language imports its schema, and builds the type from it. See
[One declaration per type](type_identity.md#one-declaration-per-type).

## Where each stands

| Language | How it works | Status |
| --- | --- | --- |
| Python | The core as a compiled extension, with dataclasses over it. | 1.0.0rc1. |
| TypeScript | In the browser: the core compiled to WebAssembly, speaking zenoh over a WebSocket to a native peer. Types are declared with a schema builder, from which TypeScript infers their static types. | Specified in the guide; not built yet. |
| Rust | The core's own crates, with a typed API over them. | The engine works; the typed API isn't built yet. |
| C/C++ | A C API, with a header-only C++ wrapper over it. | Not built yet. |

## How the two full languages differ

The guide's pages are the same for both, and so is what an object does. The differences come from
the languages and where they run:

| | Python | TypeScript |
| --- | --- | --- |
| Declaring a type | A dataclass; the schema comes from its annotations. | A schema builder, `synq.type(...).fields(...)`; the static type comes from the schema. |
| Methods and hooks | Methods on the class, with `self`. | Functions given to the builder, with the object as `self`, their first parameter. |
| Arguments | Positional or by keyword. | One object, by name. |
| Network calls | Block, or `as_async()`. | Always return a `Promise`. |
| Callbacks | On the session's delivery thread, or the asyncio loop given to it. | On the page's event loop. |
| Closing | When garbage collected, or `close()`. | Only `await obj.synq.close()`, or `await using`. |
| Type identity | From the PyPI package, or written in. | Always written in. |
| Writing WASM | Python (mamba or MicroPython), Lua, JavaScript, WebAssembly. | JavaScript, as the function itself, or any loader's source as a string. |
| Network | A zenoh peer: finds other peers by multicast. | A zenoh client over a WebSocket, to a native peer. |
| Timeouts | Seconds. | Milliseconds. |

## Python only

Some things belong to one language:

- [WASM in Python](python/wasm.md): writing WASM code in Python, compiled with mamba or run in
  MicroPython, or as WebAssembly instructions in Python syntax.
- [Moving from 0.x](python/migration.md): 0.x was Python only.
