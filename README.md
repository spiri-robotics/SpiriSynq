# SpiriSynq

SpiriSynq keeps typed objects in sync across processes, machines and languages over a
[Zenoh](https://zenoh.io) network. You declare a class once: its fields are synced, and the
methods you mark can be called from any other process. No router is needed for local use; peers
find each other directly.

## Install

```bash
pip install SpiriSynq
```

SpiriSynq requires Python 3.13 or newer. The package ships the Rust core as a compiled extension,
in wheels for Linux (glibc and musl, x86_64 and aarch64), macOS (Intel) and Windows (x86_64).

For a browser:

```bash
npm install spirisynq
```

The npm package holds the same core compiled to WebAssembly (about 0.5 MB) and an ES module with
its types. It runs in the page, over a WebSocket to a native peer that listens for it; Node is not
supported. Any process can be that peer: `synq zenoh serve --listen ws/0.0.0.0:10000`.

## An object and its mirror

Declare the type once. Both sides of the network use it, in either language.

```python
from dataclasses import dataclass

from SpiriSynq.remote_callables import remote_method
from SpiriSynq.syncable_objects import SyncableObject


@dataclass
class Counter(SyncableObject):
    synq_type_id = "0b7e3c52-9a41-4f6d-8e2b-5c19d7a4f803:1"
    value: int = 0

    @remote_method
    def reset(self, to: int = 0) -> int:
        self.value = to
        return self.value


counter = Counter("./counter", synq_authoritive=True)   # this process owns it
counter.value += 1                                      # published as it changes

# Another process would write `Counter.from_topic("myhost/counter")`.
mirror = Counter.from_topic(counter.synq_absolute_path)
print(mirror.value)            # 1: the mirror fetched the owner's state
print(mirror.reset(to=0))      # 0: the call runs on the owner, and its result comes back
```

The same object in a page. A browser has no hostname, so `baseTopic` gives it one:

```ts
import { synq, t } from "spirisynq";

await synq.open({ connect: "ws/robot1.local:10000", baseTopic: "dashboard" });

const Counter = synq
  .type("Counter", { id: "0b7e3c52-9a41-4f6d-8e2b-5c19d7a4f803:1" })
  .fields({ value: t.int() })
  .remote("reset", {
    params: { to: t.int().default(0) },
    returns: t.int(),
    run(self, { to }) {
      self.value = to;
      return self.value;
    },
  });

const counter = await Counter.own("./counter");   // this page owns it
counter.value += 1;                               // published as it changes

// Another page would write `Counter.mirror("myhost/counter")`.
const mirror = await Counter.mirror(counter.synq.topic);
console.log(mirror.value);              // 1: the mirror fetched the owner's state
console.log(await mirror.reset({ to: 0 }));   // 0: the call runs on the owner

mirror.synq.on("value", (value) => console.log(`value is now ${value}`));
```

The TypeScript block above is `ts/examples/readme.ts`, which `tsc` type-checks, and the Python one
runs in `tests/test_readme.py`. Both take the shape the guide teaches:
[Getting started](https://spiri-robotics.github.io/SpiriSynq/guide/getting_started.html).

## Languages

| Language | Where it runs | Status |
|---|---|---|
| Python 3.13+ | any process | supported |
| TypeScript | the browser, as WebAssembly over a WebSocket | new in 1.0; Node isn't supported |

Both speak one wire protocol: per-field puts on Zenoh keys, values as YAML, and each type's schema
as JSON Schema. A process in a language nobody has written a binding for can still take part,
because the [protocol](docs/protocol.md) is the whole contract. WASM code that runs on an object is
in progress, and not documented here yet.

## How it works

Each field of each object is its own Zenoh key expression, `<topic>/<field>`. A write publishes
that value, and every process following that key applies it in arrival order: no process is a
referee. The owner is the one that answers queries (a new mirror fetches its whole state from it),
holds liveliness and runs the remote methods. Values travel typed, so nested dataclasses sync at
the sub-field level: `robot.gps.latitude` publishes on its own key.

Changes reach your code as signals and callbacks, off the network thread: on the session's executor
(a thread pool unless you give it one), or on your asyncio loop if the session has a loop. Each
object's changes arrive one at a time, in order. In the browser they arrive between your own code,
never during it. See
[Reacting to changes](https://spiri-robotics.github.io/SpiriSynq/guide/callbacks.html) and
[Where callbacks run](https://spiri-robotics.github.io/SpiriSynq/guide/callbacks.html#where-callbacks-run).

Every type has an ID that names it on the network, the same ID in every language. A class in a
package published on PyPI gets one from its package name and version; other classes write one in,
as `Counter` above does. See
[Type identity and schemas](https://spiri-robotics.github.io/SpiriSynq/type_identity.html).

## Command line

`synq` (also installed as `spirisynq`) serves and inspects the network, and moves schemas between
languages:

```console
synq zenoh serve --listen ws/0.0.0.0:10000      # a peer for browsers to connect to
synq schema export -o schemas/ myproject.types  # one <Type>.schema.json per declared type
synq schema generate -l ts -o gen/ schemas/     # TypeScript declarations from those schemas
```

The CLI tab-completes topics and type names; `synq _complete-server` is the daemon its shell scripts
talk to. See [the command line](https://spiri-robotics.github.io/SpiriSynq/cli.html).

## Docs

The full documentation, including the API reference, is at
https://spiri-robotics.github.io/SpiriSynq/. Each release attaches it as a PDF. `docs-0.x/` in this checkout
holds the documentation of the Python-only releases before 1.0.

## Development

```console
nix develop .#rust   # the Rust toolchain, the wasm32 target, node, typescript, vale
uv sync              # creates .venv and uv.lock; commit uv.lock
make check           # what CI runs: lint, tests with 100% coverage, docs, Rust, TypeScript
```

Tests open one local Zenoh peer on a random TCP port and turn multicast scouting off, so a test run
never needs a router or the network. `ts/` holds the TypeScript package; `rust/ARCHITECTURE.md`
records how the core is built.

## Releasing

1. Move the `## Unreleased` entries in `CHANGES.md` under the new version, and revise
   `revisions.yaml` if what the docs say changed.
2. Set the version in `pyproject.toml` and in `ts/package.json`, then `uv lock`. A pre-release
   written for Python as `1.0.0rc1` is written for npm as `1.0.0-rc.1`; a tag that doesn't match
   both fails CI.
3. Tag `vX.Y.Z` and push the tag. CI then:
   - builds and smoke-tests every wheel on its own platform, and installs the sdist, before
     publishing anything to PyPI (trusted publishing);
   - publishes the npm package with provenance, under `latest`, or under `next` for a pre-release;
   - publishes the docs for that version, with its PDF, beside the others on GitHub Pages;
   - attaches the docs' controlled PDF to the release.

The npm publish needs one-time setup: an `npm` environment in the repository settings, and a trusted
publisher for `.github/workflows/npm-publish.yml`.

## First-time GitHub setup

Docs are published to GitHub Pages by `.github/workflows/docs.yml`, every version side by
side on the `gh-pages` branch. Once the first run on `main` has created that branch, turn
Pages on in **Settings → Pages → Build and deployment → Source: Deploy from a branch →
`gh-pages`, `/ (root)`**.

## Template

Generated from [SpiriProjectTemplates](https://github.com/spiri-robotics/SpiriProjectTemplates).
Pull in template changes with `uvx copier update`.

## License

Licensed under the MIT License.
