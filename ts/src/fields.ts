// Field descriptions (`t`), the JSON Schema each writes, and values to and from the core's JSON.
//
// Values cross to the core as code sees them (see rust/spirisynq-web/src/bridge.rs):
// `{"value": <JSON>, "marks": {"bytes": [path, ...]}}`, bytes as base64 at marked paths. The core
// reads them guided by the schema, so `3` is a float where a field is `t.float()`.

import type { TypeDef } from "./types.js";

export type Kind =
  | "int" | "int64" | "float" | "bool" | "str" | "bytes" | "list" | "map" | "set" | "link" | "struct" | "any";

/** A field's priority: one of the presets in `qos`. */
export type Priority = { readonly priority: string };
/** Whether a value lost in transit is sent again: `qos.reliable` or `qos.drop`. */
export type Reliability = { readonly reliable: boolean };

export const qos = {
  realtime: { priority: "real_time" } as Priority,
  interactive_high: { priority: "interactive_high" } as Priority,
  interactive_low: { priority: "interactive_low" } as Priority,
  data_high: { priority: "data_high" } as Priority,
  data: { priority: "data" } as Priority,
  data_low: { priority: "data_low" } as Priority,
  background: { priority: "background" } as Priority,
  reliable: { reliable: true } as Reliability,
  drop: { reliable: false } as Reliability,
};

interface Settings {
  default?: { value: unknown };
  optional: boolean;
  priority?: string;
  reliable: boolean;
  ignoreIncoming: boolean;
  lazy: boolean;
  onDemand: boolean;
  skipSync: boolean;
  skipRehydrate: boolean;
}

const PLAIN: Settings = {
  optional: false,
  reliable: false,
  ignoreIncoming: false,
  lazy: false,
  onDemand: false,
  skipSync: false,
  skipRehydrate: false,
};

export type Json = null | boolean | number | bigint | string | Json[] | { [key: string]: Json };

/** A field's description: its type, default and settings. Each method returns a new one. */
export class Field {
  constructor(
    readonly kind: Kind,
    readonly item: Describes | null = null,
    readonly target: (() => TypeDef) | null = null,
    readonly settings: Settings = PLAIN,
  ) {}

  private with(changes: Partial<Settings>): Field {
    return new Field(this.kind, this.item, this.target, { ...this.settings, ...changes });
  }

  default(value: unknown): Field {
    return this.with({ default: { value } });
  }
  optional(): Field {
    return this.with({ optional: true });
  }
  qos(priority: Priority): Field {
    return this.with({ priority: priority.priority });
  }
  reliability(r: Reliability): Field {
    return this.with({ reliable: r.reliable });
  }
  ignoreIncoming(): Field {
    return this.with({ ignoreIncoming: true });
  }
  lazy(): Field {
    return this.with({ lazy: true });
  }
  onDemand(): Field {
    return this.with({ onDemand: true });
  }
  skipSync(): Field {
    return this.with({ skipSync: true });
  }
  skipRehydrate(): Field {
    return this.with({ skipRehydrate: true });
  }
}

/** A struct's fields, and whether its values are frozen: published whole. */
export interface StructLike {
  readonly isStruct: true;
  readonly name: string;
  readonly fieldMap: Record<string, Describes>;
  readonly isFrozen: boolean;
  readonly tag: string;
}

export type Describes = Field | StructLike | TypeDef;

export function isStruct(d: unknown): d is StructLike {
  return typeof d === "object" && d !== null && (d as StructLike).isStruct === true;
}

export function isType(d: unknown): d is TypeDef {
  return typeof d === "object" && d !== null && (d as { isType?: boolean }).isType === true;
}

export const t = {
  int: () => new Field("int"),
  int64: () => new Field("int64"),
  float: () => new Field("float"),
  bool: () => new Field("bool"),
  str: () => new Field("str"),
  bytes: () => new Field("bytes"),
  list: (item: Describes) => new Field("list", item),
  map: (item: Describes) => new Field("map", item),
  set: (item: Describes) => new Field("set", item),
  link: (target: TypeDef) => new Field("link", null, () => target),
};

/** A struct or type as a field: a struct as itself, a type as a link to it. */
export function asField(d: Describes): Field | StructLike {
  return isType(d) ? new Field("link", null, () => d) : d;
}

export function settingsOf(d: Describes): Settings {
  const f = asField(d);
  return f instanceof Field ? f.settings : PLAIN;
}

// --- schemas ----------------------------------------------------------------------------------

export const BYTES = { type: "string", contentEncoding: "base64", "x-yaml-tag": "!!binary" };

/** Allow `null`, as Python writes an optional: widen a plain `type`, else wrap it in `anyOf`. */
function nullable(schema: { [k: string]: Json }): { [k: string]: Json } {
  const type = schema.type;
  if (type === undefined || "$ref" in schema || "anyOf" in schema) {
    return { anyOf: [schema, { type: "null" }] };
  }
  const types = Array.isArray(type) ? type : [type];
  return { ...schema, type: types.includes("null") ? types : [...types, "null"] };
}

/** Builds schemas, collecting struct definitions in `defs`. */
export class SchemaBuilder {
  readonly defs: Record<string, Json> = {};

  resolve(d: Describes): { [k: string]: Json } {
    const f = asField(d);
    if (isStruct(f)) {
      return { $ref: this.struct(f) };
    }
    const schema = this.kind(f);
    return f.settings.optional ? nullable(schema) : schema;
  }

  private kind(f: Field): { [k: string]: Json } {
    switch (f.kind) {
      case "int":
      case "int64":
        return { type: "integer" };
      case "float":
        return { type: "number" };
      case "bool":
        return { type: "boolean" };
      case "str":
        return { type: "string" };
      case "bytes":
        return { ...BYTES };
      case "list":
        return { type: "array", items: this.resolve(f.item!) };
      case "set":
        return { type: "array", uniqueItems: true, items: this.resolve(f.item!) };
      case "map":
        return { type: "object", additionalProperties: this.resolve(f.item!) };
      case "link":
        return { type: "string", "x-yaml-tag": "!Link", "x-link": f.target!().typeId };
      case "struct":
        return this.resolve(f.item!);
      case "any":
        return {};
    }
  }

  private struct(s: StructLike): string {
    if (!(s.name in this.defs)) {
      this.defs[s.name] = {};
      const def: { [k: string]: Json } = { title: s.name, type: "object", "x-yaml-tag": s.tag };
      if (!s.isFrozen) {
        def["x-sync"] = "fields";
      }
      def.properties = this.properties(s.fieldMap, true);
      this.defs[s.name] = def;
    }
    return `#/$defs/${s.name}`;
  }

  /** The `properties` of fields, with their defaults and settings, as Python writes them. */
  properties(fields: Record<string, Describes>, synced: boolean): { [k: string]: Json } {
    const out: { [k: string]: Json } = {};
    for (const [name, d] of Object.entries(fields)) {
      const s = settingsOf(d);
      if (s.skipSync) {
        continue;
      }
      const entry = this.resolve(d);
      // A struct's default is its fields' own, which its definition says.
      const value = isStruct(asField(d)) ? undefined : defaultOf(d);
      if (value !== undefined) {
        entry.default = toJson(value, d, [], { bytes: [] });
      }
      if (s.skipRehydrate) {
        entry["x-skip-rehydrate"] = true;
      }
      if (synced) {
        if (s.priority !== undefined && s.priority !== "data") entry["x-priority"] = s.priority;
        if (s.reliable) entry["x-reliable"] = true;
        if (s.ignoreIncoming) entry["x-ignore-incoming"] = true;
        if (s.lazy) entry["x-lazy"] = true;
      }
      out[s.onDemand ? `@${name}` : name] = entry;
    }
    return out;
  }
}

// --- values -----------------------------------------------------------------------------------

/** A field's default: the one given, `null` for an optional, else its type's zero. A link has
 * none. */
export function defaultOf(d: Describes): unknown {
  const f = asField(d);
  if (isStruct(f)) {
    return Object.fromEntries(Object.entries(f.fieldMap).map(([k, v]) => [k, defaultOf(v)]));
  }
  if (f.settings.default !== undefined) {
    return copy(f.settings.default.value);
  }
  if (f.settings.optional) {
    return null;
  }
  switch (f.kind) {
    case "int":
    case "float":
      return 0;
    case "int64":
      return 0n;
    case "bool":
      return false;
    case "str":
      return "";
    case "bytes":
      return new Uint8Array();
    case "list":
      return [];
    case "map":
      return {};
    case "set":
      return new Set();
    case "struct":
      return defaultOf(f.item!);
    case "link":
    case "any":
      return undefined;
  }
}

/** A copy of a default, so instances don't share a mutable one. */
function copy(value: unknown): unknown {
  if (value instanceof Uint8Array) return value.slice();
  if (value instanceof Set) return new Set(value);
  if (Array.isArray(value)) return value.map(copy);
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, copy(v)]));
  }
  return value;
}

type Path = (string | number)[];
export interface Marks {
  bytes: Path[];
}

function base64(bytes: Uint8Array): string {
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(text);
}

export function unbase64(text: string): Uint8Array<ArrayBuffer> {
  const raw = atob(text);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

/** What a value that stands for an object, or a link, sends: its topic. */
export interface HasTopic {
  readonly topic: string;
}
export function topicOf(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value === "string") return value;
  const synq = (value as { synq?: HasTopic }).synq;
  if (synq !== undefined && typeof synq.topic === "string") return synq.topic;
  if (typeof (value as HasTopic).topic === "string") return (value as HasTopic).topic;
  throw new TypeError(`a link holds an object, a Link or a topic, not ${String(value)}`);
}

/** A value as JSON for the core, its bytes marked. */
export function toJson(value: unknown, d: Describes | null, at: Path, marks: Marks): Json {
  const f = d === null ? null : asField(d);
  if (value === null || value === undefined) return null;
  if (f !== null && isStruct(f)) {
    const out: { [k: string]: Json } = {};
    for (const [k, sub] of Object.entries(f.fieldMap)) {
      if (settingsOf(sub).skipSync) continue;
      const v = (value as Record<string, unknown>)[k];
      out[k] = toJson(v === undefined ? defaultOf(sub) : v, sub, [...at, k], marks);
    }
    return out;
  }
  const kind = f === null ? "any" : f.kind;
  if (kind === "link") return topicOf(value);
  if (kind === "struct") return toJson(value, f!.item, at, marks);
  if (value instanceof Uint8Array) {
    marks.bytes.push(at);
    return base64(value);
  }
  if (typeof value === "bigint") return value;
  if (typeof value === "number" || typeof value === "string" || typeof value === "boolean") return value;
  const item = f?.item ?? null;
  if (value instanceof Set) return [...value].map((v, i) => toJson(v, item, [...at, i], marks));
  if (Array.isArray(value)) return value.map((v, i) => toJson(v, item, [...at, i], marks));
  if (value instanceof Map) {
    return Object.fromEntries([...value].map(([k, v]) => [String(k), toJson(v, item, [...at, String(k)], marks)]));
  }
  if (typeof value === "object" && "synq" in value) return topicOf(value);
  return Object.fromEntries(
    Object.entries(value as object).map(([k, v]) => [k, toJson(v, item, [...at, k], marks)]),
  );
}

/** JSON text, with bigints as their digits. */
export function stringify(json: Json): string {
  if (typeof json === "bigint") return json.toString();
  if (Array.isArray(json)) return `[${json.map(stringify).join(",")}]`;
  if (json !== null && typeof json === "object") {
    return `{${Object.entries(json).map(([k, v]) => `${JSON.stringify(k)}:${stringify(v)}`).join(",")}}`;
  }
  return JSON.stringify(json);
}

/** A value as the core's `{"value", "marks"}` text. */
export function wrap(value: unknown, d: Describes | null): string {
  const marks: Marks = { bytes: [] };
  const json = toJson(value, d, [], marks);
  const out: { [k: string]: Json } = { value: json };
  if (marks.bytes.length > 0) out.marks = { bytes: marks.bytes };
  return stringify(out);
}

/** JSON from the core: integers beyond what a number holds exactly become bigints. */
export function parse(text: string): any {
  return JSON.parse(text, (_key, value, context?: { source?: string }) =>
    typeof value === "number" && !Number.isSafeInteger(value) && Number.isInteger(value) && context?.source !== undefined && /^-?\d+$/.test(context.source)
      ? BigInt(context.source)
      : value,
  );
}

/** How a link value is made: the binding's objects layer resolves it. */
export type MakeLink = (topic: string, target: TypeDef | null) => unknown;

/** A value from the core's `{"value", "marks"}`, as `d` describes it. */
export function unwrap(wrapped: { value: Json; marks?: { bytes?: Path[] } }, d: Describes | null, link: MakeLink): unknown {
  const marked = new Set((wrapped.marks?.bytes ?? []).map((p) => JSON.stringify(p)));
  return fromJson(wrapped.value, d, [], marked, link);
}

function fromJson(json: Json, d: Describes | null, at: Path, bytes: Set<string>, link: MakeLink): unknown {
  if (bytes.has(JSON.stringify(at))) return unbase64(json as string);
  if (json === null) return null;
  const f = d === null ? null : asField(d);
  if (f !== null && isStruct(f)) {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(json as object)) {
      out[k] = fromJson(v, f.fieldMap[k] ?? null, [...at, k], bytes, link);
    }
    return out;
  }
  const kind = f === null ? "any" : f.kind;
  const item = f?.item ?? null;
  switch (kind) {
    case "int64":
      return BigInt(json as number | bigint);
    case "link":
      return link(json as string, f!.target === null ? null : f!.target());
    case "struct":
      return fromJson(json, item, at, bytes, link);
    case "set":
      return new Set((json as Json[]).map((v, i) => fromJson(v, item, [...at, i], bytes, link)));
  }
  if (Array.isArray(json)) return json.map((v, i) => fromJson(v, item, [...at, i], bytes, link));
  if (typeof json === "object") {
    return Object.fromEntries(Object.entries(json).map(([k, v]) => [k, fromJson(v, item, [...at, k], bytes, link)]));
  }
  return json;
}
