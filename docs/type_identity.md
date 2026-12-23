# Type identity and schemas

## Schemas

Every syncable type has a JSON Schema (2020-12, with SpiriSynq's own `x-` keywords). SpiriSynq
builds it from the type's declaration: fields and their types, remote methods with their parameters and
return types, links to other syncable types, and WASM methods.

The schema is the only description of a type that leaves the language that declared it. SpiriSynq's core uses it to
work out which keys an object publishes and subscribes to. Other processes fetch it from the
object's owner, and bindings for other languages build their mirrors from it.

## `$id`

Each schema has an `$id` that names the type. You usually don't write it: SpiriSynq takes it from
the PyPI distribution the class belongs to.

```
urn:pypi:<distribution>:<version>:<import path>
```

For example, `Camera` in the `spiricamera` package, version 0.3.4:

```
urn:pypi:spiricamera:0.3.4:spiricamera.camera.Camera
```

The import path is the one you'd use to import the class. Unreleased code, such as an editable
install or local changes, uses the same form with whatever version the installed package
reports. If an editable install uses a different name for the distribution and the import,
SpiriSynq can also identify the distribution from a path in its `.pth` file. For example,
a distribution called `expose-synq` can provide the module `synq_expose.fs`.

### Types that aren't in a PyPI package

A class that doesn't belong to a distribution on PyPI must carry its own identity: a UUID you
generate once and keep, and a version.

```python
@dataclass
class Gripper(SyncableObject):
    synq_type_id = "6f1c2a9e-4b7d-4e2a-9c1f-3d8b5e0a7c42:1"
    closed: bool = False
```

Generate the UUID with `python -c "import uuid; print(uuid.uuid4())"`. Change the version when
the type changes.

Creating an instance of a class that has neither raises `TypeError`, naming the class.

### TypeScript types

A TypeScript type always carries its own identity, in the same form: SpiriSynq can't find out at
run time which npm package a module came from.

```ts
export const Gripper = synq
  .type("Gripper", { id: "e2b84f17-93ac-4d5e-b061-7a3c9d2f8e54:1" })
  .fields({ closed: t.bool() });
```

Generate the UUID with `crypto.randomUUID()`, and change the version when the type changes. A
struct (`synq.struct`) carries an identity the same way, as a Python dataclass outside a PyPI
package does.

## One declaration per type

A type is declared once, in one language, and that declaration is its only source of truth: its
fields, its remote methods and its WASM code. The `$id` names that one declaration. Never
declare a type a second time, in another language or the same one, with its `$id`: two
declarations are two sources of truth, which drift apart.

Once it leaves the declaring code, a type's definition is its schema. The declaring project
exports its schemas at build time, and every other project generates its code from them; see
[Sharing types between projects](guide/sharing_types.md).

The generated code builds the type from the schema, with a function each language has:

:::::{tab-set}
:sync-group: lang

::::{tab-item} Python
:sync: python

`get_schema(cls)` gives a class's schema, and `class_from_schema(schema)`, in `SpiriSynq.schema`,
builds a class from one. `links={type_id: cls}` gives the classes of the types its fields link
to; a link to any other type holds a `Link`. Types that link to each other can't be built one
before the other: `classes_from_schemas(schemas, links=...)` builds them together, and returns
their classes by `$id`.

:::{admonition} Not in 1.0.0rc1
:class: warning

`class_from_schema` and `classes_from_schemas` aren't in 1.0.0rc1. `SpiriSynq.syncable_objects.untyped_class(schema)` builds
a class with the schema's fields alone, typed `Any`.
:::
::::

::::{tab-item} TypeScript
:sync: typescript

`synq.schemaOf(type)` gives a type's schema, and `synq.fromSchema(schema)` builds a type from
one. TypeScript infers the type's static type from the schema when the schema is a literal,
`as const`, as generated modules write it. `links: { [typeId]: () => Type }` gives the types its
fields link to, each through a function, so that modules can import each other when their types
link to each other; they're called once every module has loaded. A link to any other type holds
a `Link`.
::::
:::::

## Changing a type

SpiriSynq has no rules for evolving a type. Keeping a type compatible with older readers is up
to you; WASM properties can help, by standing in for fields you've removed (see
[Methods and properties](guide/methods.md)).

If two processes use different versions of a type, SpiriSynq at most reports the difference.
