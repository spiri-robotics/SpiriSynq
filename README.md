# SpiriSynq

SpiriSynq keeps Python dataclass instances in sync across processes, machines, and languages over a [Zenoh](https://zenoh.io) pub/sub network. Define a typed dataclass, point multiple instances at the same topic, and field changes flow between them automatically.

```python
from dataclasses import dataclass
from SpiriSynq.syncable_objects import SyncableObject

@dataclass
class Telemetry(SyncableObject):
    altitude: float = 0.0
    battery: int = 100

# Process A — owns the data
t = Telemetry("drone/telemetry", synq_authoritive=True)
t.altitude = 42.5  # published to the network automatically

# Process B — mirrors it
mirror = Telemetry.from_topic("drone/telemetry")
print(mirror.altitude)  # 42.5
```

## Installation

```bash
pip install SpiriSynq
```

Requires Python 3.13+. A Zenoh router is optional for local use: peers discover each other directly.

## How it works

Each syncable field maps to a Zenoh key expression `<topic>/<field>`. When a field changes, psygnal fires a signal, SpiriSynq serialises the new value to YAML, and publishes it. All subscribers on the same topic receive the update and apply it in-place without echo-looping it back.

Nested dataclass fields sync at the sub-field level: a change to `robot.gps.latitude` publishes to `<topic>/gps/latitude`, not `<topic>/gps`. Inherit from `SubSyncableDataclass` to make a nested type fully evented without Zenoh overhead; alternatively, use `@dataclass(frozen=True)` for immutable value objects that are replaced atomically.

## Authoritative vs mirror

Sync is **bidirectional**: every instance both publishes its own changes and receives changes from others. `synq_authoritive` controls only the queryable side:

- **Authoritative** (`synq_authoritive=True`): registers Zenoh queryables for full-state rehydration on connect, `@remote_method` RPCs, and schema/discovery endpoints. Sets the base topic prefix from the hostname.
- **Mirror** (default): publishes and receives field changes just like an authoritative instance, but forwards RPC calls to the authoritative node rather than running them locally.

```python
# Both sides can write — sync is bidirectional
counter = Counter("myapp/counter", synq_authoritive=True)
mirror = Counter.from_topic("myapp/counter")
mirror.value = 99  # received by counter
```

## Remote methods

`@remote_method` exposes a method as a Zenoh queryable. Mirrors call it transparently: the call is routed to the authoritative node and the return value is sent back.

```python
from SpiriSynq.remote_callables import remote_method

@dataclass
class Robot(SyncableObject):
    status: str = "idle"

    @remote_method
    def arm(self, mode: str = "auto") -> str:
        self.status = "armed"
        return f"armed in {mode} mode"

# From a mirror — works exactly like a local call
robot = Robot.from_topic("fleet/robot1")
result = robot.arm(mode="manual")  # "armed in manual mode"
```

Generator and async generator methods are supported. The mirror receives a regular Python generator that streams values as each reply arrives.

Custom timeouts: `robot.arm.timeout(5.0)(mode="manual")`.

## Discovery

```python
from SpiriSynq.session import current_session

session = current_session.get()
for metadata in session.list_topics():
    print(metadata["topic"], metadata["classes"])

# Filter by type
for metadata in session.list_topics(type_filter="Robot"):
    robot = Robot.from_topic(metadata["topic"])
```

## Cross-language compatibility

The wire format is plain Zenoh with YAML payloads. Any node that implements the [SpiriSynq protocol](docs/protocol.md): three built-in callables, per-field puts, and a JSON Schema describing each object, is a first-class participant. No library required on the other end.

### TypeScript and the browser

TypeScript declares the same objects: `synq.type(...)`, mirrors, and remote calls. The core runs in
the page as WebAssembly (553 kB) over a real Zenoh client on a WebSocket link, so no router plugin
and no server-side proxy is involved. A release tag publishes it to npm as `spirisynq`, at the Python
package's version:

```console
npm install spirisynq
```

`ts/` is the source. To build the package from this checkout instead, use `nix develop .#rust`, which
has the wasm32 target, wasm-bindgen-cli, binaryen, node and typescript.

```console
nix develop .#rust -c make ts-build   # the wasm core into ts/pkg, then ts/dist with npm run build
cd ts && npm pack                     # the tarball: dist/src and dist/pkg
```

## Key configuration options

| Field | Default | Purpose |
|---|---|---|
| `synq_authoritive` | `False` | Register queryables; answer rehydration and RPC calls |
| `synq_publish` | `True` | Publish local changes to the network |
| `synq_receive` | `True` | Apply incoming changes from the network |
| `sync_lazy_publish` | `False` | Skip publishing when no subscribers are present |
| `synq_auto_start` | `True` | Call `sync()` automatically on construction |

## Docs

The full documentation, including the API reference, is at
https://spiri-robotics.github.io/SpiriSynq/. Each release also attaches it as a PDF.

## Development

```console
uv sync          # creates .venv and uv.lock; commit uv.lock
make check       # what CI runs: lint, tests, docs, the Rust core, the TypeScript package
```

## Releasing

1. Move the `## Unreleased` entries in `CHANGES.md` under the new version.
2. Bump `version` in `pyproject.toml`, then `uv lock`.
3. Tag `vX.Y.Z` and push the tag. CI then:
   - publishes the package to PyPI (trusted publishing; the tag must match the version);
   - attaches the docs' controlled PDF to the release.

## First-time GitHub setup

Docs are published to GitHub Pages by `.github/workflows/docs.yml`. Turn it on once, in
**Settings → Pages → Build and deployment → Source: GitHub Actions**.

## Template

Generated from [SpiriProjectTemplates](https://github.com/spiri-robotics/SpiriProjectTemplates).
Pull in template changes with `uvx copier update`.

## License
Licensed under the MIT License.
