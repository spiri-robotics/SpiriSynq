"""The JSON Schema (2020-12) of a syncable type, in the format the core reads.

A type's schema is the only description of it that leaves Python: the core works out the
object's keys from it, and other processes and languages build their mirrors from it. See
`rust/ARCHITECTURE.md`, "Schema format".

`get_schema(cls)` writes a class's schema; `class_from_schema(schema)` builds a class from one,
for code generated from another project's exported schemas.
"""

from __future__ import annotations

import base64
import collections.abc
import contextlib
import dataclasses
import enum
import importlib.metadata
import inspect
import json
import re
import sys
import types as _types
import typing
from pathlib import Path
from typing import Any, Literal, NewType, Union, get_args, get_origin

from psygnal.containers import EventedDict, EventedList, EventedSet

from SpiriSynq.link import Link
from SpiriSynq.values import hints_of, key_name, tag_of, wire_fields

SCHEMA_VERSION = 3
"""Value of `x-spirisynq-schema` on every root schema."""

JSON_SCHEMA_DIALECT = "https://json-schema.org/draft/2020-12/schema"

INT_KEY_PATTERN = "^-?[0-9]+$"
"""`propertyNames` pattern of a mapping with integer keys, which also says `x-key-type`."""

JsonSchema = NewType("JsonSchema", dict)
"""Return annotation for methods that return a JSON Schema document."""

_PRIMITIVES = (  # order matters: bool is a subclass of int
    (bool, "boolean"),
    (int, "integer"),
    (float, "number"),
    (str, "string"),
)

_GENERATOR_ORIGINS = {
    collections.abc.Generator,
    collections.abc.Iterator,
    collections.abc.Iterable,
    collections.abc.AsyncGenerator,
    collections.abc.AsyncIterator,
    collections.abc.AsyncIterable,
}

_SAFE_FACTORIES = {list, dict, set, frozenset, tuple, str, int, float, bool, bytes,
                   EventedList, EventedDict, EventedSet}  # fmt: skip

_NO_VALUE = object()

BYTES = {"type": "string", "contentEncoding": "base64", "x-yaml-tag": "!!binary"}


# --- type identity --------------------------------------------------------------------------


def _editable_distribution(module: str) -> str | None:
    """Match a loaded module to an editable install whose RECORD lists only a .pth file."""
    source = getattr(sys.modules.get(module), "__file__", None)
    if not source:
        return None
    source = Path(source).resolve()
    for dist in importlib.metadata.distributions():
        if not getattr(getattr(dist.origin, "dir_info", None), "editable", False):
            continue
        for entry in dist.files or ():
            if entry.suffix != ".pth":
                continue
            path = Path(entry.locate())
            with contextlib.suppress(OSError, UnicodeError):
                for line in path.read_text(encoding="utf-8").splitlines():
                    # Only inspect path entries. Never execute a .pth import hook.
                    if not line or line.startswith(("#", "import ", "import\t")):
                        continue
                    target = path.parent.joinpath(line.rstrip(), *module.split("."))
                    if source in (
                        target.with_suffix(".py").resolve(),
                        (target / "__init__.py").resolve(),
                    ):
                        return dist.name
    return None


def type_id(cls: type) -> str:
    """The `$id` of a syncable type: from its own `synq_type_id`, or its PyPI distribution.

    `TypeError`, naming the class, if it has neither.
    """
    own = cls.__dict__.get("synq_type_id")
    if own:
        # `<uuid>:<version>`, or a whole URI of the type's own.
        return own if own.startswith("urn:") or "://" in own else f"urn:uuid:{own}"
    module = cls.__module__
    top = module.split(".", 1)[0]
    names = importlib.metadata.packages_distributions().get(top, [])
    if not names and (editable := _editable_distribution(module)):
        names = [editable]
    for name in [*names, top]:
        try:
            dist = importlib.metadata.distribution(name)
        except importlib.metadata.PackageNotFoundError:
            continue
        return f"urn:pypi:{dist.metadata['Name']}:{dist.version}:{module}.{cls.__qualname__}"
    raise TypeError(
        f"{cls.__qualname__} has no type identity: it isn't in a package installed from PyPI, "
        f"so give it one with synq_type_id = '<uuid>:<version>' (see 'Type identity and "
        f"schemas' in the docs)"
    )


def _has_identity(cls: type) -> bool:
    try:
        type_id(cls)
    except TypeError:
        return False
    return True


# --- the builder ----------------------------------------------------------------------------


def get_schema(cls: type) -> dict:
    """The schema of a syncable type, a dataclass or a TypedDict. Cached per syncable class."""
    from SpiriSynq.syncable_objects import SyncableObject

    if isinstance(cls, type) and issubclass(cls, SyncableObject):
        cached = cls.__dict__.get("_synq_schema")
        if cached is None:
            cached = _Builder().syncable(cls)
            cls._synq_schema = cached
        return cached
    return _Builder().document(cls)


class _Builder:
    def __init__(self):
        self.defs: dict[str, dict] = {}
        self.def_names: dict[type, str] = {}

    def document(self, cls: type) -> dict:
        schema: dict = {"$schema": JSON_SCHEMA_DIALECT}
        schema.update(self.typeddict(cls) if typing.is_typeddict(cls) else self.dataclass(cls))
        if self.defs:
            schema["$defs"] = self.defs
        return schema

    def syncable(self, cls: type) -> dict:
        from SpiriSynq import wasm
        from SpiriSynq.remote_callables import RemoteMethod
        from SpiriSynq.syncable_objects import SyncableObject

        schema: dict = {
            "$schema": JSON_SCHEMA_DIALECT,
            "x-spirisynq-schema": SCHEMA_VERSION,
            "$id": type_id(cls),
        }
        bases = [
            type_id(b)
            for b in cls.__mro__[1:]
            if issubclass(b, SyncableObject) and b is not SyncableObject and _has_identity(b)
        ]
        if bases:
            schema["x-bases"] = bases
        schema.update(self.dataclass(cls))
        methods = {}
        for _, member in members(cls):
            if isinstance(member, RemoteMethod):
                methods[member.name] = self.remote_method(member)
        if methods:
            schema["x-remote-methods"] = dict(sorted(methods.items()))
        code = wasm.entries(cls, self)
        if code:
            schema["x-wasm"] = code
        if self.defs:
            schema["$defs"] = self.defs
        return schema

    def dataclass(self, c: type) -> dict:
        from SpiriSynq.syncable_objects import SubSyncableDataclass, SyncableObject

        hints = hints_of(c)
        fields = c.synq_fields() if issubclass(c, SyncableObject) else wire_fields(c)
        skip_rehydrate: set = set()
        for k in c.__mro__:
            skip_rehydrate |= set(k.__dict__.get("synq_skip_rehydrate", ()))

        properties = {}
        for f in fields:
            entry = self.resolve(hints.get(f.name, f.type))
            if f.metadata.get("help"):
                entry["description"] = f.metadata["help"]
            default = _field_default(f)
            if default is not _NO_VALUE:
                entry["default"] = default
            if f.name in skip_rehydrate:
                entry["x-skip-rehydrate"] = True
            if issubclass(c, (SyncableObject, SubSyncableDataclass)):
                entry.update(_settings(c, f.name))
            properties[key_name(c, f.name)] = entry

        schema: dict = {"title": c.__name__, "type": "object"}
        if not issubclass(c, SyncableObject):
            schema["x-yaml-tag"] = f"!{tag_of(c)}"
        if issubclass(c, SubSyncableDataclass):
            schema["x-sync"] = "fields"
        if doc := _docstring(c):
            schema["description"] = doc
        schema["properties"] = properties
        return schema

    def typeddict(self, c: type) -> dict:
        hints = hints_of(c)
        schema: dict = {"title": c.__name__, "type": "object"}
        if doc := _docstring(c):
            schema["description"] = doc
        schema["properties"] = {k: self.resolve(v) for k, v in hints.items()}
        schema["required"] = sorted(c.__required_keys__)
        return schema

    def parameters(self, func, skip: int, leave_out=()) -> dict:
        """The object schema of `func`'s parameters after the first `skip`."""
        sig = inspect.signature(func)
        hints = hints_of(func)
        properties, required = {}, []
        for pname, p in list(sig.parameters.items())[skip:]:
            if pname in leave_out or p.kind in (p.VAR_POSITIONAL, p.VAR_KEYWORD):
                continue
            entry = self.resolve(hints[pname]) if pname in hints else {}
            if p.default is inspect.Parameter.empty:
                required.append(pname)
            else:
                default = _json_value(p.default)
                if default is not _NO_VALUE:
                    entry["default"] = default
            properties[pname] = entry
        return {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": False,
        }

    def remote_method(self, method) -> dict:
        entry: dict = {}
        if doc := _docstring(method.func):
            entry["description"] = doc
        if method.key is not None:
            entry["x-key"] = method.key
        func, skip = method.caller_signature()
        entry["parameters"] = self.parameters(func, skip, leave_out=method.query_params(func))
        entry["returns"] = self.returns(method)
        if method.is_generator:
            entry["x-generator"] = True
        if not method.guard:
            entry["x-unguarded"] = True
        return entry

    def returns(self, method) -> dict:
        """The schema of each value a caller gets."""
        if method.after_call_func is not None:
            hint = hints_of(method.after_call_func).get("return", _NO_VALUE)
            return self.yields(hint)
        if method.raw:
            return {}  # whatever its replies carry
        hint = hints_of(method.func).get("return", _NO_VALUE)
        if method.is_generator:
            return self.yields(hint)
        return {} if hint is _NO_VALUE else self.resolve(hint)

    def yields(self, hint) -> dict:
        if hint is _NO_VALUE or get_origin(hint) not in _GENERATOR_ORIGINS:
            return {}
        args = get_args(hint)
        return self.resolve(args[0]) if args else {}

    # --- types ------------------------------------------------------------------------------

    def resolve(self, t) -> dict:
        if t is typing.Any or t is object:
            return {}
        if t is None or t is type(None):
            return {"type": "null"}
        if t is JsonSchema:
            return {"$ref": JSON_SCHEMA_DIALECT}

        origin, args = get_origin(t), get_args(t)

        if origin is Literal:
            return _literal(args)
        if origin is Union or origin is _types.UnionType:
            members = [a for a in args if a is not type(None)]
            nullable = len(members) < len(args)
            if len(members) == 1:
                schema = self.resolve(members[0])
                return _nullable(schema) if nullable else schema
            any_of = [self.resolve(a) for a in members]
            if nullable:
                any_of.append({"type": "null"})
            return {"anyOf": any_of}
        if origin in (list, collections.abc.Sequence, collections.abc.MutableSequence):
            return {"type": "array", "items": self.resolve(args[0]) if args else {}}
        if origin is tuple:
            if len(args) == 2 and args[1] is Ellipsis:
                return {"type": "array", "items": self.resolve(args[0])}
            if not args:  # tuple[()]: a bare `tuple` has no origin
                return {"type": "array", "maxItems": 0}
            if args:
                return {
                    "type": "array",
                    "prefixItems": [self.resolve(a) for a in args],
                    "items": False,
                    "minItems": len(args),
                }
        if origin in (set, frozenset, collections.abc.Set, collections.abc.MutableSet):
            return {"type": "array", "uniqueItems": True,
                    "items": self.resolve(args[0]) if args else {}}  # fmt: skip
        if origin in (dict, collections.abc.Mapping, collections.abc.MutableMapping):
            values = self.resolve(args[1]) if len(args) > 1 else {}
            schema = {"type": "object", "additionalProperties": values}
            if args and args[0] is int:
                # JSON's keys are strings: say which strings, and that they stand for integers.
                schema["propertyNames"] = {"pattern": INT_KEY_PATTERN}
                schema["x-key-type"] = "integer"
            return schema
        if origin is not None:
            return self.resolve(origin)
        if isinstance(t, type):
            return self.resolve_class(t)
        return {}  # forward references, TypeVars...: anything

    def resolve_class(self, t: type) -> dict:
        from SpiriSynq.syncable_objects import SyncableObject

        if issubclass(t, SyncableObject):
            return {"type": "string", "x-yaml-tag": "!Link", "x-link": type_id(t)}
        if issubclass(t, Link):
            return {"type": "string", "x-yaml-tag": "!Link"}
        if typing.is_typeddict(t):
            return self.ref(t, self.typeddict)
        if dataclasses.is_dataclass(t):
            return self.ref(t, self.dataclass)
        if issubclass(t, enum.Enum):
            values = [_json_value(m.value) for m in t]
            return {"enum": values, "x-python-type": t.__name__}
        if issubclass(t, (bytes, bytearray)):
            return dict(BYTES)
        if issubclass(t, (EventedList, list, tuple)):
            return {"type": "array"}
        if issubclass(t, (EventedSet, set, frozenset)):
            return {"type": "array", "uniqueItems": True}
        if issubclass(t, (EventedDict, dict)):
            return {"type": "object"}
        for base, name in _PRIMITIVES:
            if issubclass(t, base):
                schema = {"type": name}
                # A primitive subclass (e.g. RootFrame(str)) may carry its own tag.
                if t is not base and "yaml_tag" in t.__dict__:
                    schema["x-yaml-tag"] = f"!{tag_of(t)}"
                return schema
        # An application type with its own wire form: nothing we can describe.
        return {"x-python-type": t.__name__}

    def ref(self, t: type, build) -> dict:
        name = self.def_names.get(t)
        if name is None:
            name = t.__name__
            n = 2
            while name in self.defs:
                name, n = f"{t.__name__}{n}", n + 1
            self.def_names[t] = name
            self.defs[name] = {}  # a placeholder, so recursive types end
            self.defs[name] = build(t)
        return {"$ref": f"#/$defs/{name}"}


def members(cls: type):
    """`(name, attribute)` for each attribute of `cls` and its bases, the nearest first."""
    seen = set()
    for klass in cls.__mro__:
        # A snapshot: looking members over may cache things on the class.
        for name, member in list(klass.__dict__.items()):
            if name not in seen:
                seen.add(name)
                yield name, member


# --- helpers --------------------------------------------------------------------------------


def _json_type(value) -> str:
    """The JSON type of a literal's value: `null`, a primitive's, or `string` (bytes)."""
    names = [name for base, name in _PRIMITIVES if isinstance(value, base)]
    return "null" if value is None else (names or ["string"])[0]


def _literal(values) -> dict:
    enum_values = [_json_value(v) for v in values]
    types = list(dict.fromkeys(_json_type(v) for v in enum_values))
    return {"type": types[0] if len(types) == 1 else types, "enum": enum_values}


def _nullable(schema: dict) -> dict:
    """Allow `null` in `schema`: widen a plain `type`, else wrap it in `anyOf`."""
    t = schema.get("type")
    if t is None or "$ref" in schema or "anyOf" in schema:
        return {"anyOf": [schema, {"type": "null"}]}
    schema = dict(schema)
    types = t if isinstance(t, list) else [t]
    if "null" not in types:
        schema["type"] = [*types, "null"]
    if "enum" in schema and None not in schema["enum"]:
        schema["enum"] = [*schema["enum"], None]
    return schema


def _docstring(obj) -> str | None:
    """The object's own docstring, cleaned; `None` for a dataclass's generated one."""
    doc = obj.__dict__.get("__doc__") if isinstance(obj, type) else getattr(obj, "__doc__", None)
    if not doc:
        return None
    generated = rf"{re.escape(getattr(obj, '__name__', ''))}\(.*\)"
    # @dataclass sets __doc__ to "Name(field: type = default, ...)" when there's none.
    if dataclasses.is_dataclass(obj) and re.fullmatch(generated, doc.strip(), re.S):
        return None
    return inspect.cleandoc(doc) or None


def _settings(c: type, name: str) -> dict:
    """A field's settings that differ from the defaults, as its schema carries them.

    Read from the class that lists the field, as the core's options are."""
    from SpiriSynq import qos

    out: dict = {}
    priority = c.__dict__.get(f"{name}_qos")
    if isinstance(priority, qos.Priority) and priority is not qos.data:
        out["x-priority"] = priority.name
    reliability = c.__dict__.get(f"{name}_reliability")
    if isinstance(reliability, qos.Reliability) and reliability.reliable:
        out["x-reliable"] = True
    if c.__dict__.get(f"{name}_ignore_incoming"):
        out["x-ignore-incoming"] = True
    if c.__dict__.get(f"{name}_lazy"):
        out["x-lazy"] = True
    return out


def _field_default(f: dataclasses.Field):
    if f.default is not dataclasses.MISSING:
        return _json_value(f.default)
    if f.default_factory in _SAFE_FACTORIES:  # type: ignore[comparison-overlap]
        return _json_value(f.default_factory())  # type: ignore[misc]
    return _NO_VALUE


def _json_value(value: Any):
    """`value` as plain JSON data, or `_NO_VALUE` if it has no JSON form."""
    if value is None or type(value) in (bool, int, float, str):
        return value
    if isinstance(value, enum.Enum):
        return _json_value(value.value)
    for base in (bool, int, float, str):
        if isinstance(value, base):
            return base(value)
    if isinstance(value, (bytes, bytearray)):
        return base64.b64encode(value).decode("ascii")
    if isinstance(value, Link):
        return value.topic
    if isinstance(value, (list, tuple, set, frozenset, EventedList, EventedSet)):
        items = [_json_value(v) for v in value]
        if _NO_VALUE in items:
            return _NO_VALUE
        if isinstance(value, (set, frozenset, EventedSet)):
            with contextlib.suppress(TypeError):
                items.sort()
        return items
    if isinstance(value, (dict, EventedDict)):
        out = {}
        for k, v in value.items():
            v = _json_value(v)
            if not isinstance(k, (str, int)) or isinstance(k, bool) or v is _NO_VALUE:
                return _NO_VALUE
            out[str(k)] = v
        return out
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return _json_value({f.name: getattr(value, f.name) for f in wire_fields(type(value))})
    return _NO_VALUE


# --- schema files ---------------------------------------------------------------------------


def declared_types(*modules: str) -> list[type]:
    """The syncable classes declared in the modules named, and in every module of the packages
    named: not those they import from elsewhere, nor classes built from schemas."""
    import importlib
    import pkgutil

    from SpiriSynq.syncable_objects import SyncableObject

    names: list[str] = []
    for name in modules:
        module = importlib.import_module(name)
        names.append(module.__name__)
        if hasattr(module, "__path__"):
            names += [m.name for m in pkgutil.walk_packages(module.__path__, f"{name}.")]
    found: dict[str, type] = {}
    for name in dict.fromkeys(names):
        for member in vars(importlib.import_module(name)).values():
            if (
                isinstance(member, type)
                and issubclass(member, SyncableObject)
                and member.__module__ == name
                and not member.__dict__.get("_synq_from_schema")
            ):
                found.setdefault(f"{name}.{member.__qualname__}", member)
    return list(found.values())


def schema_text(schema: dict) -> str:
    """A schema as the text of its exported file: JSON, the same for the same schema.

    JSON has no bytes: a compiled module's code (a `wasm` entry's `source`) is its base64."""

    def encode(value):
        if isinstance(value, bytes):
            return base64.b64encode(value).decode("ascii")
        raise TypeError(f"a {type(value).__name__} in a schema has no JSON form")

    return json.dumps(schema, indent=2, ensure_ascii=False, default=encode) + "\n"


def read_schema_text(text: str) -> dict:
    """A schema from the text of its exported file: `schema_text`'s inverse."""
    schema = json.loads(text)
    for entry in schema.get("x-wasm", {}).values():
        if entry.get("loader") == "wasm" and isinstance(entry.get("source"), str):
            entry["source"] = base64.b64decode(entry["source"])
    return schema


# --- classes from schemas -------------------------------------------------------------------


def class_from_schema(schema: dict, links: collections.abc.Mapping[str, type] | None = None):
    """A syncable class built from a type's schema, for a project that didn't declare the type.

    It has the schema's fields, with their types, defaults and settings; its remote methods, to
    call; and its WASM code. It serves `schema` itself, unchanged. It has none of the declaring
    project's plain code, so it can own an object only if it has no remote methods to answer.

    `links` maps the `$id`s of the types its fields link to onto their classes; a link to a
    type it doesn't name holds a `Link`. A link to the type itself is to the class built.
    """
    return classes_from_schemas([schema], links)[schema["$id"]]


def classes_from_schemas(
    schemas: collections.abc.Iterable[dict], links: collections.abc.Mapping[str, type] | None = None
) -> dict[str, type]:
    """Classes built from several types' schemas at once, by `$id`, as `class_from_schema` builds
    each: for types that link to each other, so none can be built before the others.

    A link to one of the types is to its class; `links` names classes for the rest.
    """
    schemas = list(schemas)
    roots = {s["$id"]: type("_Root", (_Self,), {}) for s in schemas}
    shared = _Shared()
    readers = [_Reader(s, {**(links or {}), **roots}, shared) for s in schemas]
    classes = {r.schema["$id"]: r.build() for r in readers}
    shared.pending.update({roots[i]: cls for i, cls in classes.items()})
    readers[0].finish()
    return classes


class _Self:
    """Stands for a class that isn't built yet, in annotations; replaced once it is."""


@dataclasses.dataclass
class _Shared:
    """What the readers of types built together share."""

    pending: dict[type, Any] = dataclasses.field(default_factory=dict)  # placeholder -> class
    built: list[type] = dataclasses.field(default_factory=list)
    stubs: list = dataclasses.field(default_factory=list)  # functions whose hints may hold some


class _Reader:
    def __init__(self, schema: dict, links: collections.abc.Mapping[str, type], shared: _Shared):
        self.schema = schema
        self.links = dict(links)
        self.defs: dict[str, type] = {}
        self.shared = shared
        self.pending = shared.pending
        self.tagged: dict[tuple[type, str], type] = {}

    def finish(self) -> None:
        """Puts the classes they stand for in place of placeholders, once all are built."""
        for built in self.shared.built:
            for f in dataclasses.fields(built):
                f.type = built.__annotations__[f.name] = self.resolve(f.type)
        for func in self.shared.stubs:
            func.__annotations__ = {k: self.resolve(v) for k, v in func.__annotations__.items()}
            signature = func.__signature__
            func.__signature__ = signature.replace(parameters=[
                p.replace(annotation=self.resolve(p.annotation))
                for p in signature.parameters.values()
            ])  # fmt: skip

    def build(self) -> type:
        from SpiriSynq.remote_callables import RemoteMethod
        from SpiriSynq.syncable_objects import SyncableObject

        schema = self.schema
        namespace: dict = {
            "synq_type_id": schema["$id"],
            "_synq_schema": schema,
            "_synq_from_schema": True,
        }
        if doc := schema.get("description"):
            namespace["__doc__"] = doc
        fields = self.fields(schema.get("properties", {}), namespace)
        for name, entry in schema.get("x-remote-methods", {}).items():
            method = RemoteMethod(self.stub(name, entry["parameters"], entry.get("returns", {}),
                                            generator=entry.get("x-generator", False)),
                                  key=entry.get("x-key"))  # fmt: skip
            method.name = name
            namespace[name] = method
        self.wasm(schema.get("x-wasm", {}), namespace)
        name = schema.get("title", "Untyped")
        cls = dataclasses.make_dataclass(
            name if name.isidentifier() else "Untyped", fields, bases=(SyncableObject,),
            namespace=namespace,
        )  # fmt: skip
        self.shared.built.append(cls)
        return cls

    def fields(self, properties: dict, namespace: dict) -> list:
        """The dataclass fields of `properties`, with their settings put in `namespace`."""
        from SpiriSynq import qos

        out, skip_rehydrate = [], set()
        for key, entry in properties.items():
            name = key.removeprefix("@")
            entry = entry if isinstance(entry, dict) else {}
            if key.startswith("@"):
                namespace[f"{name}_on_demand"] = True
            if entry.get("x-skip-rehydrate"):
                skip_rehydrate.add(name)
            if "x-priority" in entry:
                presets = {p.name: p for p in qos.PRIORITIES}
                namespace[f"{name}_qos"] = presets[entry["x-priority"]]
            if entry.get("x-reliable"):
                namespace[f"{name}_reliability"] = qos.reliable
            for setting in ("ignore_incoming", "lazy"):
                if entry.get(f"x-{setting.replace('_', '-')}"):
                    namespace[f"{name}_{setting}"] = True
            hint = self.hint(entry)
            out.append((name, hint, self.default(entry, hint)))
        if skip_rehydrate:
            namespace["synq_skip_rehydrate"] = skip_rehydrate
        return out

    def default(self, entry: dict, hint):
        if "default" not in entry:
            return dataclasses.field(default=None)
        value = entry["default"]
        if isinstance(value, (list, dict)) or self.wants_bytes(entry):
            return dataclasses.field(default_factory=lambda: self.python(value, hint))
        return dataclasses.field(default=value)

    @staticmethod
    def wants_bytes(entry: dict) -> bool:
        return entry.get("x-yaml-tag") == "!!binary" or entry.get("contentEncoding") == "base64"

    def python(self, value, hint):
        """A JSON default as the value `hint` asks for."""
        from SpiriSynq.values import from_value

        return from_value(_core_value(value, hint), self.resolve(hint))

    # --- types ------------------------------------------------------------------------------

    def hint(self, s) -> Any:
        if s is True or not isinstance(s, dict) or not s:
            return Any
        if "$ref" in s:
            return self.ref(s["$ref"])
        if "anyOf" in s:
            members = [self.hint(b) for b in s["anyOf"]]
            return Union[tuple(members)] if len(members) > 1 else members[0]  # noqa: UP007
        if "enum" in s:
            return Literal[tuple(s["enum"])]
        t = s.get("type")
        if isinstance(t, list):
            members = [type(None) if one == "null" else self.hint({**s, "type": one}) for one in t]
            return Union[tuple(members)] if len(members) > 1 else members[0]  # noqa: UP007
        if "x-link" in s:
            return self.links.get(s["x-link"], Link)
        tag = s.get("x-yaml-tag")
        if tag == "!Link":
            return Link
        if t == "string":
            return bytes if self.wants_bytes(s) else self.primitive(str, tag)
        if t == "integer":
            return self.primitive(int, tag)
        if t == "number":
            return self.primitive(float, tag)
        if t == "boolean":
            return bool
        if t == "null":
            return type(None)
        if t == "array":
            if s.get("maxItems") == 0:
                return tuple[()]
            if "prefixItems" in s:
                return tuple[tuple(self.hint(i) for i in s["prefixItems"])]
            item = self.hint(s.get("items", {}))
            return set[item] if s.get("uniqueItems") else list[item]
        if t == "object":
            key = int if s.get("x-key-type") == "integer" else str
            return dict[key, self.hint(s.get("additionalProperties", {}))]
        return Any

    def primitive(self, base: type, tag: str | None) -> type:
        """`base`, or a subclass of it with the local tag `tag`."""
        if not tag or not tag.startswith("!") or tag.startswith("!!"):
            return base
        cls = self.tagged.get((base, tag))
        if cls is None:
            cls = self.tagged[(base, tag)] = type(tag[1:], (base,), {"yaml_tag": tag})
        return cls

    def ref(self, ref: str) -> Any:
        if ref == JSON_SCHEMA_DIALECT:
            return dict
        name = ref.removeprefix("#/$defs/")
        if name in self.defs:
            return self.defs[name]
        entry = self.schema.get("$defs", {}).get(name, {})
        if "required" in entry and "x-yaml-tag" not in entry:
            return dict  # a TypedDict: a plain mapping on the wire
        from SpiriSynq.syncable_objects import SubSyncableDataclass

        placeholder = self.defs[name] = type(name, (_Self,), {})
        namespace: dict = {"yaml_tag": entry.get("x-yaml-tag", f"!{name}")}
        fields = self.fields(entry.get("properties", {}), namespace)
        base = (SubSyncableDataclass,) if entry.get("x-sync") == "fields" else ()
        cls = dataclasses.make_dataclass(entry.get("title", name), fields, bases=base,
                                         namespace=namespace)  # fmt: skip
        self.defs[name] = self.pending[placeholder] = cls
        self.shared.built.append(cls)
        return cls

    def resolve(self, hint) -> Any:
        """`hint` with every placeholder replaced by the class it stands for, once it's built."""
        if isinstance(hint, type) and issubclass(hint, _Self):
            return self.pending.get(hint, hint)
        origin, args = get_origin(hint), get_args(hint)
        if origin is None or not args or origin is Literal:
            return hint
        args = tuple(self.resolve(a) for a in args)
        if origin is Union or origin is _types.UnionType:
            return Union[args]  # noqa: UP007
        return origin[args]

    # --- code -------------------------------------------------------------------------------

    def stub(self, name: str, parameters: dict, returns: dict, *, generator: bool = False):
        """A function with the signature `parameters` describe, whose body says it has none."""

        def no_code(self, *args, **kwargs):
            raise NotImplementedError(
                f"{name} has no code here: its type was built from a schema, and only the "
                f"project that declared it can run it"
            )

        def no_code_generator(self, *args, **kwargs):
            yield no_code(self, *args, **kwargs)

        func = no_code_generator if generator else no_code
        params = [inspect.Parameter("self", inspect.Parameter.POSITIONAL_OR_KEYWORD)]
        annotations: dict = {}
        required = set(parameters.get("required", ()))
        for pname, entry in parameters.get("properties", {}).items():
            hint = self.resolve(self.hint(entry))
            default = inspect.Parameter.empty
            if pname not in required:
                default = self.python(entry["default"], hint) if "default" in entry else None
            params.append(inspect.Parameter(pname, inspect.Parameter.KEYWORD_ONLY,
                                            default=default, annotation=hint))  # fmt: skip
            annotations[pname] = hint
        result = self.resolve(self.hint(returns))
        annotations["return"] = collections.abc.Iterator[result] if generator else result
        func.__signature__ = inspect.Signature(params)
        func.__annotations__ = annotations
        func.__name__ = func.__qualname__ = name
        self.shared.stubs.append(func)
        return func

    def wasm(self, entries: dict, namespace: dict) -> None:
        """Members for the code the core runs on this side: properties, methods, field hooks.

        Mirror callbacks and call hooks need no member: the core runs them by itself."""
        from SpiriSynq.wasm import WasmFunction

        for key, e in entries.items():
            role = e.get("role")
            if role not in ("property", "method", "before_send", "after_receive"):
                continue
            func = self.stub(key, e.get("params", {}), e.get("returns", {}))
            code = WasmFunction(func, e["loader"], e.get("source", ""), e["entry"])
            code.name = key
            if role == "property":
                namespace[key] = property(code)
            elif role == "method":
                namespace[key] = code
            else:
                of = e["of"] if isinstance(e["of"], str) else e["of"][0]
                namespace[f"{of.removeprefix('@')}_{role}"] = code


def _core_value(value, hint):
    """A JSON default as the core would hand it over: bytes decoded, dataclasses tagged."""
    from SpiriSynq import _core
    from SpiriSynq.values import tag_of

    origin, args = get_origin(hint), get_args(hint)
    if hint is bytes and isinstance(value, str):
        return base64.b64decode(value)
    if isinstance(hint, type) and dataclasses.is_dataclass(hint) and isinstance(value, dict):
        hints = typing.get_type_hints(hint)
        return _core.Tagged(tag_of(hint), {k: _core_value(v, hints.get(k, Any))
                                           for k, v in value.items()})  # fmt: skip
    if origin in (Union, _types.UnionType):  # only defaults that aren't null get here
        return _core_value(value, next(a for a in args if a is not type(None)))
    if isinstance(value, list) and args:
        return [_core_value(v, args[0]) for v in value]
    if isinstance(value, dict) and len(args) == 2:
        return {(int(k) if args[0] is int else k): _core_value(v, args[1])
                for k, v in value.items()}  # fmt: skip
    return value
