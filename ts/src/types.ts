// Syncable types and structs, as `synq.type` and `synq.struct` build them, or `synq.fromSchema`
// reads them, and the schema each serves.

import { notYet } from "./errors.js";
import {
  BYTES,
  Field,
  SchemaBuilder,
  asField,
  isStruct,
  toJson,
  type Describes,
  type Json,
  type StructLike,
} from "./fields.js";
import { mirrorObject, ownObject } from "./session.js";

/** A function a type runs: `self` first. */
type Fn = (self: any, ...args: any[]) => any;

export interface RemoteDef {
  readonly name: string;
  readonly params: Record<string, Describes>;
  readonly returns: Describes | null;
  /** Replies with any number of values (`stream`), rather than exactly one. */
  readonly stream: boolean;
  readonly key?: string;
  readonly timeout?: number;
  /** The owner's code; a type read from its schema has none. */
  readonly run?: Fn;
  /** Bytes in, bytes out: `run` reads the query itself and answers with samples of its own. */
  readonly raw?: boolean;
  /** The caller sends the call itself, as arguments or as its own sample, once. */
  readonly beforeCall?: Fn;
  /** The caller turns the replies it got into the values this call yields. */
  readonly afterCall?: Fn;
}

export interface Callback {
  readonly name: string;
  readonly fields: string[];
  readonly fn: Fn;
}

/** What a field's code does at its ends: `beforeSend` publishes the write, `afterReceive` reads
 * what arrived. Either works on its own; both run synchronously. */
export interface FieldHooks {
  beforeSend?: Fn;
  afterReceive?: Fn;
}

/** Check a field's hooks: only the two this version runs, and each is this copy's own code. */
function checkHooks(owner: string, field: string, hooks: FieldHooks): void {
  if (Object.values(hooks).some((fn) => fn !== undefined && typeof fn !== "function")) notYet("WASM code");
  for (const name of Object.keys(hooks)) {
    if (name !== "beforeSend" && name !== "afterReceive") {
      throw new TypeError(`${owner}.${field} has no hook \`${name}\`: only \`beforeSend\` and \`afterReceive\``);
    }
  }
}

interface Parts {
  fieldMap: Record<string, Describes>;
  properties: Record<string, Fn>;
  methods: Record<string, Fn>;
  remotes: Record<string, RemoteDef>;
  onOwner: Callback[];
  onMirror: Callback[];
  hooks: Record<string, FieldHooks>;
}

const EMPTY: Parts = {
  fieldMap: {},
  properties: {},
  methods: {},
  remotes: {},
  onOwner: [],
  onMirror: [],
  hooks: {},
};

function typeIdOf(id: string): string {
  return id.startsWith("urn:") || id.includes("://") ? id : `urn:uuid:${id}`;
}

function isAsync(fn: Function): boolean {
  return fn.constructor.name === "AsyncFunction" || fn.constructor.name === "AsyncGeneratorFunction";
}

/** A syncable type: its fields, code and remote methods. Each step returns a new one. */
export class TypeDef {
  readonly isType = true;
  private cached: Json | null = null;

  constructor(
    readonly name: string,
    readonly typeId: string,
    readonly parts: Parts = EMPTY,
    /** The schema it was read from, which it serves unchanged. */
    readonly given: Json | null = null,
  ) {}

  private with(changes: Partial<Parts>): TypeDef {
    return new TypeDef(this.name, this.typeId, { ...this.parts, ...changes }, this.given);
  }

  private taken(name: string): void {
    const p = this.parts;
    if (name === "synq") {
      throw new TypeError("`synq` is SpiriSynq's own name on every object, and can't be a member's");
    }
    if (name in p.fieldMap || name in p.properties || name in p.methods || name in p.remotes) {
      throw new TypeError(`${this.name} already has a member named \`${name}\``);
    }
  }

  fields(fields: Record<string, Describes>): TypeDef {
    for (const name of Object.keys(fields)) this.taken(name);
    return this.with({ fieldMap: { ...this.parts.fieldMap, ...fields } });
  }

  property(name: string, get: Fn | Describes, code?: unknown): TypeDef {
    if (code !== undefined) notYet("WASM code");
    this.taken(name);
    return this.with({ properties: { ...this.parts.properties, [name]: get as Fn } });
  }

  method(name: string, fn: Fn | object, code?: unknown): TypeDef {
    if (code !== undefined) notYet("WASM code");
    this.taken(name);
    return this.with({ methods: { ...this.parts.methods, [name]: fn as Fn } });
  }

  remote(name: string, spec: any, code?: unknown): TypeDef {
    if (code !== undefined || (spec.run !== undefined && typeof spec.run !== "function")) notYet("WASM code");
    this.taken(name);
    const def: RemoteDef = {
      name,
      params: spec.params ?? {},
      returns: spec.stream ?? spec.returns ?? null,
      stream: spec.stream !== undefined,
      key: spec.key,
      timeout: spec.timeout,
      run: spec.run,
      beforeCall: spec.beforeCall,
      afterCall: spec.afterCall,
    };
    return this.with({ remotes: { ...this.parts.remotes, [name]: def } });
  }

  /** A remote method that carries its own bytes: `run` reads the query as it arrived and yields
   * `Reply` objects, and an `afterCall` reads the replies the same way. `returns` is what callers
   * get out of `afterCall`, not what the owner sends. */
  remoteRaw(name: string, spec: any): TypeDef {
    const code = [spec.run, spec.beforeCall, spec.afterCall].filter((f) => f !== undefined);
    if (code.length === 0) {
      throw new TypeError(`${this.name}.${name} needs \`run\`, \`beforeCall\` or \`afterCall\`: nobody answers it`);
    }
    if (code.some((f) => typeof f !== "function")) notYet("WASM code");
    this.taken(name);
    const def: RemoteDef = {
      name,
      params: spec.params ?? {},
      returns: spec.returns ?? null,
      stream: false,
      key: spec.key,
      timeout: spec.timeout,
      run: spec.run,
      raw: true,
      beforeCall: spec.beforeCall,
      afterCall: spec.afterCall,
    };
    return this.with({ remotes: { ...this.parts.remotes, [name]: def } });
  }

  /** Give a field its own code at each end of the trip: `beforeSend` gets the write and sends the
   * sample itself, either as bytes or the usual way; `afterReceive` reads what arrived, in any
   * encoding. A plain assignment to a hooked field never publishes through the ordinary path, so
   * its `beforeSend` decides what goes out - and returning without sending changes nothing outside
   * this process. */
  hooks(field: string, hooks: FieldHooks): TypeDef {
    if (!(field in this.parts.fieldMap)) throw new TypeError(`${this.name} has no field \`${field}\``);
    checkHooks(this.name, field, hooks);
    return this.with({ hooks: { ...this.parts.hooks, [field]: hooks } });
  }

  onOwner(name: string, field: string | string[], fn: Fn): TypeDef {
    return this.callback("onOwner", name, field, fn);
  }

  onMirror(name: string, field: string | string[], fn: Fn): TypeDef {
    if (typeof fn !== "function") notYet("WASM code");
    return this.callback("onMirror", name, field, fn);
  }

  private callback(kind: "onOwner" | "onMirror", name: string, field: string | string[], fn: Fn): TypeDef {
    if (isAsync(fn)) {
      throw new TypeError(`${kind} callback \`${name}\` can't be async: it runs in the change's own turn`);
    }
    const fields = Array.isArray(field) ? field : [field];
    for (const f of fields) {
      if (!(f in this.parts.fieldMap)) throw new TypeError(`${this.name} has no field \`${f}\``);
    }
    return this.with({ [kind]: [...this.parts[kind], { name, fields, fn }] });
  }

  /** Own an object of this type at `topic`, with `values` set. */
  own(topic: string, values: Record<string, unknown> = {}): Promise<any> {
    return ownObject(this, topic, values);
  }

  /** Mirror the object at `topic`, once its owner's state has arrived. */
  mirror(topic: string, options: { followLinks?: boolean } = {}): Promise<any> {
    return mirrorObject(this, topic, options.followLinks ?? true);
  }

  /** The type's schema: the one it was read from, or built from its declaration. */
  get schema(): Json {
    if (this.given !== null) return this.given;
    if (this.cached === null) {
      const builder = new SchemaBuilder();
      const schema: { [k: string]: Json } = {
        $schema: "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        $id: this.typeId,
        title: this.name,
        type: "object",
        properties: builder.properties(this.parts.fieldMap, true),
      };
      const remotes = Object.keys(this.parts.remotes).sort();
      if (remotes.length > 0) {
        schema["x-remote-methods"] = Object.fromEntries(
          remotes.map((name) => [name, remoteSchema(this.parts.remotes[name], builder)]),
        );
      }
      if (Object.keys(builder.defs).length > 0) schema.$defs = builder.defs;
      this.cached = schema;
    }
    return this.cached;
  }
}

function remoteSchema(r: RemoteDef, builder: SchemaBuilder): Json {
  const entry: { [k: string]: Json } = {};
  if (r.key !== undefined) entry["x-key"] = r.key;
  const properties: { [k: string]: Json } = {};
  const required: string[] = [];
  for (const [name, d] of Object.entries(r.params)) {
    const p = builder.resolve(d);
    const f = asField(d);
    if (f instanceof Field && f.settings.default !== undefined) {
      p.default = toJson(f.settings.default.value, d, [], { bytes: [] });
    } else if (f instanceof Field && f.settings.optional) {
      p.default = null;
    } else {
      required.push(name);
    }
    properties[name] = p;
  }
  entry.parameters = { type: "object", properties, required, additionalProperties: false };
  // No `returns`: it returns nothing, as Python's `-> None` says. A raw method answers with samples,
  // so what a caller gets is whatever `afterCall` makes of them: no schema says that.
  entry.returns = r.returns === null ? (r.raw ? {} : { type: "null" }) : builder.resolve(r.returns);
  if (r.stream) entry["x-generator"] = true;
  return entry;
}

/** A struct: fields that travel as one value, watched field by field unless frozen. */
export class StructType implements StructLike {
  readonly isStruct = true;

  constructor(
    readonly name: string,
    readonly id: string,
    readonly fieldMap: Record<string, Describes> = {},
    readonly isFrozen = false,
    readonly tag = `!${name}`,
    /** Hooks of this struct's own fields, by member name. A schema carries none: hooks are code. */
    readonly fieldHooks: Record<string, FieldHooks> = {},
  ) {}

  fields(fields: Record<string, Describes>): StructType {
    return new StructType(
      this.name,
      this.id,
      { ...this.fieldMap, ...fields },
      this.isFrozen,
      this.tag,
      this.fieldHooks,
    );
  }

  frozen(): StructType {
    if (Object.keys(this.fieldHooks).length > 0) {
      throw new TypeError(`${this.name} has field hooks: freezing it would leave them with no field to hook`);
    }
    return new StructType(this.name, this.id, this.fieldMap, true, this.tag, this.fieldHooks);
  }

  optional(): Field {
    return new Field("struct", this).optional();
  }

  /** Give one of this struct's fields its own code at each end of the trip, as `TypeBuilder.hooks`
   * does for an object's field. The struct is the hook's `self`, so the same hooks run wherever the
   * struct is used; a frozen struct has no field of its own on the wire to hook. */
  hooks(field: string, hooks: FieldHooks): StructType {
    if (!(field in this.fieldMap)) throw new TypeError(`${this.name} has no field \`${field}\``);
    checkHooks(this.name, field, hooks);
    if (this.isFrozen) {
      // A frozen struct is one value on the wire: there's no key of its own for a hook to sit on.
      throw new TypeError(`${this.name} is frozen: its fields travel as one value, so none has a hook of its own`);
    }
    return new StructType(
      this.name,
      this.id,
      this.fieldMap,
      this.isFrozen,
      this.tag,
      { ...this.fieldHooks, [field]: hooks },
    );
  }
}

export function type(name: string, options: { id: string }): TypeDef {
  return new TypeDef(name, typeIdOf(options.id));
}

export function struct(name: string, options: { id: string }): StructType {
  return new StructType(name, options.id);
}

// --- types from schemas -----------------------------------------------------------------------

type Schema = { [k: string]: Json };

/** Reads a schema's fields back as `t` descriptions. */
class Reader {
  private readonly structs = new Map<string, StructType>();

  constructor(
    private readonly root: Schema,
    private readonly links: Record<string, () => TypeDef>,
  ) {}

  describe(s: Json | undefined): Field | StructType {
    if (s === undefined || s === null || typeof s !== "object" || Array.isArray(s)) return new Field("any");
    const schema = s as Schema;
    if (typeof schema.$ref === "string") return this.ref(schema.$ref);
    if (Array.isArray(schema.anyOf)) {
      const members = schema.anyOf.filter((m) => (m as Schema)?.type !== "null");
      const nullable = members.length < schema.anyOf.length;
      const one = members.length === 1 ? this.describe(members[0]) : new Field("any");
      return nullable ? asOptional(one) : one;
    }
    if (Array.isArray(schema.type)) {
      const types = schema.type.filter((x) => x !== "null");
      const one = types.length === 1 ? this.describe({ ...schema, type: types[0] }) : new Field("any");
      return types.length < schema.type.length ? asOptional(one) : one;
    }
    if (typeof schema["x-link"] === "string") {
      const target = this.links[schema["x-link"]] ?? null;
      return new Field("link", null, target);
    }
    if (schema["x-yaml-tag"] === BYTES["x-yaml-tag"]) return new Field("bytes");
    switch (schema.type) {
      case "integer":
        return new Field("int");
      case "number":
        return new Field("float");
      case "boolean":
        return new Field("bool");
      case "string":
        return new Field("str");
      case "array":
        return new Field(schema.uniqueItems === true ? "set" : "list", this.describe(schema.items));
      case "object":
        return new Field("map", this.describe(schema.additionalProperties));
    }
    return new Field("any");
  }

  private ref(ref: string): Field | StructType {
    const name = ref.replace("#/$defs/", "");
    const known = this.structs.get(name);
    if (known !== undefined) return known;
    const def = ((this.root.$defs as Schema | undefined)?.[name] ?? {}) as Schema;
    if (typeof def["x-yaml-tag"] !== "string") return new Field("map", new Field("any"));
    const tag = def["x-yaml-tag"];
    const s = new StructType(String(def.title ?? name), "", {}, def["x-sync"] !== "fields", tag);
    this.structs.set(name, s);
    Object.assign(s.fieldMap, this.fields((def.properties ?? {}) as Schema));
    return s;
  }

  fields(properties: Schema): Record<string, Describes> {
    const out: Record<string, Describes> = {};
    for (const [key, entry] of Object.entries(properties)) {
      // A property that isn't an object at all (`true`, `false`, null) describes nothing. Python's
      // `hint` reads those as Any, so read them as a field of anything instead of failing on them.
      const e = (entry !== null && typeof entry === "object" && !Array.isArray(entry) ? entry : {}) as Schema;
      let d = this.describe(e);
      if (d instanceof Field) {
        if ("default" in e) d = d.default(e.default);
        if (key.startsWith("@")) d = d.onDemand();
        if (e["x-skip-rehydrate"] === true) d = d.skipRehydrate();
        if (typeof e["x-priority"] === "string") d = d.qos({ priority: e["x-priority"] });
        if (e["x-reliable"] === true) d = d.reliability({ reliable: true });
        if (e["x-ignore-incoming"] === true) d = d.ignoreIncoming();
        if (e["x-lazy"] === true) d = d.lazy();
      }
      out[key.replace(/^@/, "")] = d;
    }
    return out;
  }
}

function asOptional(d: Field | StructType): Field | StructType {
  return d.optional();
}

/** A type built from its schema: its fields and remote methods, to call. It serves the schema
 * unchanged. `links` gives the types its links are to, by `$id`, each through a function. */
export function fromSchema(schema: Json, options: { links?: Record<string, () => TypeDef> } = {}): TypeDef {
  const root = schema as Schema;
  const links = { ...options.links };
  let self: TypeDef | null = null;
  links[String(root.$id)] ??= () => self!;
  const reader = new Reader(root, links);
  const remotes: Record<string, RemoteDef> = {};
  for (const [name, entry] of Object.entries((root["x-remote-methods"] ?? {}) as Schema)) {
    const e = entry as Schema;
    const params = (e.parameters ?? {}) as Schema;
    const required = new Set((params.required ?? []) as string[]);
    const paramMap = reader.fields((params.properties ?? {}) as Schema);
    for (const p of Object.keys(paramMap)) {
      if (!required.has(p) && paramMap[p] instanceof Field && (paramMap[p] as Field).settings.default === undefined) {
        paramMap[p] = (paramMap[p] as Field).optional();
      }
    }
    remotes[name] = {
      name,
      params: paramMap,
      returns: reader.describe(e.returns),
      stream: e["x-generator"] === true,
      key: typeof e["x-key"] === "string" ? e["x-key"] : undefined,
    };
  }
  const title = typeof root.title === "string" ? root.title : "Untyped";
  const parts: Parts = {
    ...EMPTY,
    fieldMap: reader.fields((root.properties ?? {}) as Schema),
    remotes,
  };
  self = new TypeDef(title, String(root.$id), parts, schema);
  return self;
}

/** A type's schema. */
export function schemaOf(type: TypeDef): Json {
  return type.schema;
}

export { isStruct };
