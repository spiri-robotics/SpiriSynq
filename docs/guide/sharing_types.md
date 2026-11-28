# Sharing types between projects

A type is declared once, in one language, in the project that owns its definition. Every other
project uses it through its **schema**: a JSON Schema file, which is the type's definition once
it leaves the declaring code (see
[One declaration per type](../type_identity.md#one-declaration-per-type)).

So sharing a type takes two steps, both at build time, with no network and no running owner:

1. The declaring project **exports** its schemas, one file per type, as part of its build.
1. Each project that uses them **generates** code from the schema files, in its own language.

```
battery-firmware (Python)        dashboard (TypeScript)
  battery.py                       schemas/Battery.schema.json   (copied, or from a package)
    │ synq schema export             │ spirisynq schema generate
    ▼                                ▼
  schemas/Battery.schema.json      src/generated/Battery.ts
```

The generator is the Rust core's, the same in every language's command line, so every language
reads a schema the same way.

## Exporting schemas

`schema export` loads the declaring code, finds every syncable type declared in it, and writes
each type's schema to a file named after the type: `Battery.schema.json`. Types it only imports
from elsewhere are left to the project that declares them.

An exported schema is complete: it carries the type's structs, and all of its WASM code,
however large, so a generated type never needs to fetch code from an owner. It is the same
schema the declaring code serves at run time.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`synq schema export` imports the modules or packages it is given:

```bash
synq schema export battery_firmware --out schemas/
```

A class whose `$id` comes from its PyPI distribution exports with the version installed, so run
the export from the build that makes the release, after installing the package.
:::

:::{tab-item} TypeScript
:sync: typescript

`spirisynq schema export` imports the modules it is given, and finds the types they export:

```bash
npx spirisynq schema export src/types.ts --out schemas/
```

The command runs in Node, at build time. Declaring a type needs no network, so the modules load
there as they do in the browser, but they mustn't touch browser APIs when they're imported.
:::
::::

### Keeping exported schemas current

An exported schema that no longer matches the code is a type with two definitions. Export in the
same build that releases the code, and check in CI that the files are current: with `--check`,
`schema export` writes nothing, and fails, listing the types whose files differ from what the code
declares now.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```bash
synq schema export battery_firmware --out schemas/ --check
```
:::

:::{tab-item} TypeScript
:sync: typescript

```bash
npx spirisynq schema export src/types.ts --out schemas/ --check
```
:::
::::

### Publishing schemas

How the files reach other projects is up to you: checked in beside the code, attached to a
release, or shipped in a package. Whichever you choose, a consumer should get the schemas of the
version of the type it builds against, not whatever is newest.

## Generating code

`schema generate` reads schema files and writes a module per type, in the language you ask for.
A generated module holds the schema itself and builds the type from it: it declares nothing, and
has nothing to keep in step by hand. Regenerate it when the schema changes.

A link to another type is typed by that type's generated module, so give `schema generate` the
schema of every type the schemas link to. A link to a type it has no schema for holds an object
whose fields it doesn't know, and the generator warns about it. With `--check`, it writes
nothing, and fails if any module differs from what it would write: a build can check that the
generated code is current.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

```bash
synq schema generate --lang python schemas/*.schema.json --out src/dashboard/generated/
```

Each module embeds the schema and builds the class with `class_from_schema`, and a stub beside it
(`battery.pyi`) gives type checkers the class's fields and methods. Types that link to each
other, directly or through others, are built together, in a module their own modules import
them from (`_linked_dock_truck.py`):

```python
from dashboard.generated.battery import Battery

mirror = Battery.from_topic("robot1/battery")
```
:::

:::{tab-item} TypeScript
:sync: typescript

```bash
npx spirisynq schema generate --lang ts schemas/*.schema.json --out src/generated/
```

Each module exports the schema as a literal, `as const`, and the type built from it with
`synq.fromSchema`, so TypeScript infers its fields and methods from the schema, and a link's
type from the module of the type it links to:

```ts
import { Battery } from "./generated/Battery";

const mirror = await Battery.mirror("robot1/battery");
```
:::
::::

## What a generated type has

A type built from its schema has everything the schema carries:

- its fields, with their types and settings;
- its remote methods, to call;
- its WASM code: properties, methods, mirror callbacks, and field and call hooks, which run
  exactly as they do in the declaring project.

It doesn't have the declaring project's plain code: that exists only there. Anything a mirror in
another project should run belongs in WASM (see [Writing code in WASM](wasm.md)). That includes a
field's own encoding: a `before_send` or `after_receive` in plain code encodes values only the
declaring project can decode.

A generated type mirrors the type's objects fully. It can own one only if everything an owner
runs is WASM (see [A portable owner](wasm.md#a-portable-owner)): it has no other code to answer
remote methods with.

## Schemas from the network

An owner serves its type's schema, and a mirror can be made from it at run time, without
generated code: useful for tools, such as the `synq` command line, that mirror whatever they find.
Such a mirror knows the type only once it starts, so code using it can't be checked against the
type when it's built.

::::{tab-set}
:sync-group: lang

:::{tab-item} Python
:sync: python

`session.from_topic_untyped(topic)` mirrors an object with the schema its owner serves.
:::

:::{tab-item} TypeScript
:sync: typescript

`await synq.session().mirrorUntyped(topic)` mirrors an object with the schema its owner serves.
:::
::::

`synq topic schema TOPIC` prints the schema an object serves, to read it. It is the schema of
whatever version that owner runs; build against exported files, not this.
