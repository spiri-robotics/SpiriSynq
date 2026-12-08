// The API's types, as the guide specifies them (checked by ts/prototype's examples). The
// runtime in the other modules is typed loosely; index.ts gives it these types.
import type { Link, ObjectNotFound } from "./session.js";

// --- fields -------------------------------------------------------------------------------

declare const FIELD: unique symbol;

/** A field's description: its value type `T`, and whether it has a default `D`. */
export interface Field<T, D extends boolean = false> {
  readonly [FIELD]: { value: T; hasDefault: D };
  default(value: T): Field<T, true>;
  optional(): Field<T | undefined, true>;
  qos(priority: Priority): Field<T, D>;
  reliability(r: Reliability): Field<T, D>;
  ignoreIncoming(): Field<T, D>;
  lazy(): Field<T, D>;
  onDemand(): Field<T, D>;
  skipSync(): Field<T, D>;
  skipRehydrate(): Field<T, D>;
}

export type Priority = { readonly priority: string };
export type Reliability = { readonly reliable: boolean };

/** What a field, struct or type describes. */
type Describes = Field<any, boolean> | StructType<any, any> | AnyType;
export type ValueOf<F> =
  F extends Field<infer T, any> ? T
  : F extends StructType<infer Fs, any> ? Values<Fs>
  : F extends TypeBuilder<any, any, any> ? Instance<F>
  : never;
type HasDefault<F> = F extends Field<any, infer D> ? D : true; // a struct has its zero
type FieldMap = { [name: string]: Describes };
type Values<Fs extends FieldMap> = { -readonly [K in keyof Fs]: ValueOf<Fs[K]> };

/** Arguments a caller passes: those with defaults may be left out. */
type ArgsIn<P extends FieldMap> = {
  [K in keyof P as HasDefault<P[K]> extends true ? never : K]: ValueOf<P[K]>;
} & { [K in keyof P as HasDefault<P[K]> extends true ? K : never]?: ValueOf<P[K]> };
/** Arguments a method gets: every one, defaults filled in. */
type ArgsOut<P extends FieldMap> = { [K in keyof P]: ValueOf<P[K]> };
type Call<P extends FieldMap, R> = {} extends ArgsIn<P>
  ? (args?: Simplify<ArgsIn<P>>) => R
  : (args: Simplify<ArgsIn<P>>) => R;
type Simplify<T> = { [K in keyof T]: T[K] } & {};

export declare namespace t {
  function int(): Field<number>;
  function int64(): Field<bigint>;
  function float(): Field<number>;
  function bool(): Field<boolean>;
  function str(): Field<string>;
  function bytes(): Field<Uint8Array>;
  function list<F extends Describes>(item: F): Field<ValueOf<F>[]>;
  function map<F extends Describes>(item: F): Field<Record<string, ValueOf<F>>>;
  function set<F extends Describes>(item: F): Field<Set<ValueOf<F>>>;
  function link<Ty extends AnyType>(target: Ty): Field<LinkValue<Ty>>;
}

/** A link field's value: a mirror (or owner) of its target, or a placeholder. */
type LinkValue<Ty extends AnyType> = Instance<Ty> | Link<Ty> | ObjectNotFound<Ty>;

// --- code ---------------------------------------------------------------------------------

declare const WASM: unique symbol;
/** Code that runs in WebAssembly, standing for a function of type `F`. */
export interface Wasm<F> {
  readonly [WASM]: F;
}
export declare namespace wasm {
  function js<F extends (...args: any[]) => any>(fn: F): Wasm<F>;
  function lua(source: string): Wasm<any>;
  function javascript(source: string): Wasm<any>;
}

// --- the object ---------------------------------------------------------------------------

export interface Query {
  /** The key the call arrived on, with its placeholders filled in. */
  key: string;
  parameters: Map<string, string>;
  payload: Uint8Array | null;
  /** How the payload was encoded; empty when there was none. */
  encoding: string;
  attachment: Uint8Array | null;
}
/** One reply to a call: `payload` as it came, its `encoding` and `attachment`. A raw remote method
 * yields them; an `afterCall` reads them. `Reply.encode(value)` and `reply.decode()` write and read
 * a value the usual way. */
export interface Reply {
  readonly payload: Uint8Array;
  readonly encoding: string;
  readonly attachment: Uint8Array | null;
  decode(): unknown;
}
export interface Sample {
  readonly payload: Uint8Array;
  readonly encoding: string;
  readonly attachment?: Uint8Array;
  /** Read a sample written the usual way (`application/yaml`) as a value. */
  decode(): unknown;
  send(
    payload: Uint8Array,
    options?: { encoding?: string; attachment?: Uint8Array; qos?: Priority; reliability?: Reliability },
  ): void;
  sendValue(
    value: unknown,
    options?: { attachment?: Uint8Array; qos?: Priority; reliability?: Reliability },
  ): void;
}
export interface CallBuilder<P extends FieldMap> {
  sendArgs(args: ArgsOut<P>): Promise<void>;
  /** Send the call as this sample: its bytes, zenoh's selector parameters, its encoding and
   * attachment. A key template takes the arguments it names from the call, not from here. */
  send(raw: {
    payload?: Uint8Array;
    parameters?: string | Record<string, string>;
    encoding?: string;
    attachment?: Uint8Array;
  }): Promise<void>;
}

/** `obj.synq`: everything about the object that isn't one of its fields. */
export interface SynqApi<Fs extends FieldMap> {
  readonly topic: string;
  readonly alive: boolean;
  on<K extends keyof Fs & string>(field: K, cb: (value: ValueOf<Fs[K]>) => unknown): () => void;
  on(cb: (field: keyof Fs & string, value: unknown) => unknown): () => void;
  onAlive(cb: (alive: boolean) => unknown): () => void;
  onBadData(cb: (path: string, reason: string) => unknown): () => void;
  onListeners(cb: (path: string, listening: boolean) => unknown): () => void;
  hasListeners(field?: keyof Fs & string): boolean;
  /** Ask for an on-demand field's samples, and fetch its last value. Each subscription is
   * counted, so each part of a program holds its own; the function that comes back lets go. */
  subscribe(path: string): Promise<() => void>;
  close(): Promise<void>;
}

/** What `self` is in a type's code: its fields, its members so far, and `synq`. */
type Self<Fs extends FieldMap, M> = Values<Fs> & M & { readonly synq: SynqApi<Fs> };
type Async<R> = Promise<Awaited<R>>;

interface RemoteSpec<S, P extends FieldMap, R> {
  params?: P;
  key?: string;
  timeout?: number;
  // The code behind the method belongs to whoever owns the object: a type that only calls the
  // method declares `beforeCall` and `afterCall` instead.
  run?: ((self: S, args: ArgsOut<P>, query: Query | null) => R | Promise<R>) | Wasm<(self: S, args: ArgsOut<P>) => R>;
  beforeCall?(self: S, call: CallBuilder<P>, args: ArgsOut<P>): Promise<void>;
}

// --- types --------------------------------------------------------------------------------

export interface AnyType {
  readonly [INSTANCE]: object;

  /** The type's identity, `<uuid>:<version>`: how a schema and the wire name it. */
  readonly typeId: string;
}
declare const INSTANCE: unique symbol;
export type Instance<Ty extends AnyType> = Ty[typeof INSTANCE];

export interface TypeBuilder<Fs extends FieldMap, M, Calls> extends AnyType {
  readonly [INSTANCE]: Self<Fs, M> & Calls;

  fields<F2 extends FieldMap>(fields: F2): TypeBuilder<Fs & F2, M, Calls>;

  property<N extends string, R>(name: N, get: (self: Self<Fs, M>) => R):
    TypeBuilder<Fs, M & { readonly [K in N]: R }, Calls>;
  property<N extends string, F extends Describes>(
    name: N, type: F, code: Wasm<(self: Self<Fs, M>) => ValueOf<F>>,
  ): TypeBuilder<Fs, M & { readonly [K in N]: ValueOf<F> }, Calls>;

  method<N extends string, A, R>(name: N, fn: (self: Self<Fs, M>, args: A) => R):
    TypeBuilder<Fs, M & { [K in N]: (args: A) => R }, Calls>;
  method<N extends string, P extends FieldMap, F extends Describes>(
    name: N, spec: { params: P; returns: F },
    code: Wasm<(self: Self<Fs, M>, args: ArgsOut<P>) => ValueOf<F>>,
  ): TypeBuilder<Fs, M & { [K in N]: Call<P, ValueOf<F>> }, Calls>;

  remote<N extends string, P extends FieldMap = {}, F extends Describes = Field<void>>(
    name: N,
    spec: RemoteSpec<Self<Fs, M>, P, ValueOf<F>> & {
      returns?: F;
      afterCall?:
        | ((self: Self<Fs, M>, replies: AsyncIterable<Reply>) => AsyncIterable<ValueOf<F>>)
        | Wasm<(self: Self<Fs, M>, replies: Iterable<Reply>) => Iterable<ValueOf<F>>>;
    },
  ): TypeBuilder<Fs, M, Calls & { [K in N]: Call<P, Async<ValueOf<F>>> }>;
  /** A remote method whose owner runs WASM code: the code as its own argument, as `.method`. */
  remote<N extends string, P extends FieldMap, F extends Describes>(
    name: N, spec: { params: P; returns: F; key?: string; timeout?: number },
    code: Wasm<(self: Self<Fs, M>, args: ArgsOut<P>) => ValueOf<F>>,
  ): TypeBuilder<Fs, M, Calls & { [K in N]: Call<P, Async<ValueOf<F>>> }>;
  remote<N extends string, P extends FieldMap, F extends Describes>(
    name: N,
    spec: Omit<RemoteSpec<Self<Fs, M>, P, never>, "run"> & {
      stream: F;
      run(self: Self<Fs, M>, args: ArgsOut<P>, query: Query | null):
        Iterable<ValueOf<F>> | AsyncIterable<ValueOf<F>>;
    },
  ): TypeBuilder<Fs, M, Calls & { [K in N]: Call<P, AsyncIterable<ValueOf<F>>> }>;
  remoteRaw<N extends string, P extends FieldMap = {}, F extends Describes = Field<unknown>>(
    name: N,
    spec: {
      params?: P; key?: string; returns?: F;
      // The code behind the method belongs to whoever owns the object; a type that only calls it
      // declares `beforeCall` and `afterCall` instead.
      run?(self: Self<Fs, M>, query: Query, args: ArgsOut<P>): AsyncIterable<Reply>;
      beforeCall?(self: Self<Fs, M>, call: CallBuilder<P>, args: ArgsOut<P>): Promise<void>;
      afterCall?(self: Self<Fs, M>, replies: AsyncIterable<Reply>): AsyncIterable<ValueOf<F>>;
    },
  ): TypeBuilder<Fs, M, Calls & { [K in N]: Call<P, Async<ValueOf<F>>> }>;

  onOwner<K extends keyof Fs & string>(
    name: string, field: K | K[],
    fn: (self: Self<Fs, M>, change: { triggerField: K }) => void,
  ): TypeBuilder<Fs, M, Calls>;
  onMirror<K extends keyof Fs & string>(
    name: string, field: K | K[],
    fn: ((self: Self<Fs, M>, change: { triggerField: K }) => void) | Wasm<any>,
  ): TypeBuilder<Fs, M, Calls>;
  hooks<K extends keyof Fs & string>(field: K, hooks: {
    beforeSend?(self: Self<Fs, M>, value: ValueOf<Fs[K]>, sample: Sample): void;
    afterReceive?(self: Self<Fs, M>, sample: Sample): ValueOf<Fs[K]>;
  }): TypeBuilder<Fs, M, Calls>;

  own(topic: string, values?: Partial<Values<Fs>>): Promise<Instance<this> & AsyncDisposable>;
  mirror(topic: string, options?: { followLinks?: boolean }): Promise<Instance<this> & AsyncDisposable>;
}

export interface StructType<Fs extends FieldMap, M> {
  readonly [FIELD]: { value: Values<Fs>; hasDefault: true };
  fields<F2 extends FieldMap>(fields: F2): StructType<Fs & F2, M>;
  frozen(): StructType<Fs, M>;
  optional(): Field<Values<Fs> | undefined, true>;
  hooks<K extends keyof Fs & string>(field: K, hooks: {
    beforeSend?(self: Values<Fs>, value: ValueOf<Fs[K]>, sample: Sample): void;
    afterReceive?(self: Values<Fs>, sample: Sample): ValueOf<Fs[K]>;
  }): StructType<Fs, M>;
}

// --- types from schemas -------------------------------------------------------------------

type JsonSchema = { readonly [k: string]: unknown } | boolean;
/** The types a schema's links are to, by `$id`: functions, so that modules that link to each
 * other can import each other. They're called once every module has loaded. */
type Links = { readonly [id: string]: () => AnyType };
type Defs<S> = S extends { readonly $defs: infer D } ? D : {};
/** The value a JSON Schema describes, as SpiriSynq writes them. */
type FromJson<S, D, L> =
  S extends { readonly $ref: `#/$defs/${infer N}` }
    ? N extends keyof D ? FromJsonObject<D[N], D, L> : unknown
  : S extends { readonly anyOf: readonly (infer B)[] } ? FromJson<B, D, L>
  : S extends { readonly enum: readonly (infer E)[] } ? E
  : S extends { readonly "x-yaml-tag": "!!binary" } ? Uint8Array
  : S extends { readonly "x-link": infer Id }
    ? Id extends keyof L ? L[Id] extends () => (infer T extends AnyType) ? LinkValue<T> : Link : Link
  : S extends { readonly type: readonly (infer T)[] } ? FromJson<Omit<S, "type"> & { readonly type: T }, D, L>
  : S extends { readonly type: "null" } ? null
  : S extends { readonly type: "string" } ? string
  : S extends { readonly type: "integer" | "number" } ? number
  : S extends { readonly type: "boolean" } ? boolean
  : S extends { readonly type: "array"; readonly items: infer I } ? FromJson<I, D, L>[]
  : S extends { readonly type: "object"; readonly additionalProperties: infer V }
    ? Record<string, FromJson<V, D, L>>
  : unknown;
type FromJsonObject<S, D, L> = S extends { readonly properties: infer P }
  ? { -readonly [K in keyof P]: FromJson<P[K], D, L> } : unknown;

type SchemaFields<S, L> = S extends { readonly properties: infer P }
  ? { [K in keyof P as K extends `@${infer N}` ? N : K]: Field<FromJson<P[K], Defs<S>, L>, true> }
  : {};
type SchemaCalls<S, L> = S extends { readonly "x-remote-methods": infer R }
  ? {
      [K in keyof R]: R[K] extends { readonly parameters: infer P; readonly returns: infer Ret }
        ? (args: Simplify<SchemaArgs<P, Defs<S>, L>>) =>
            R[K] extends { readonly "x-generator": true }
              ? AsyncIterable<FromJson<Ret, Defs<S>, L>> : Promise<FromJson<Ret, Defs<S>, L>>
        : never;
    }
  : {};
type SchemaArgs<P, D, L> = P extends { readonly properties: infer Props; readonly required: readonly (infer Req)[] }
  ? { -readonly [K in keyof Props as K extends Req ? K : never]: FromJson<Props[K], D, L> }
    & { -readonly [K in keyof Props as K extends Req ? never : K]?: FromJson<Props[K], D, L> }
  : {};

// --- the module ---------------------------------------------------------------------------

export declare namespace synq {
  function type(name: string, options: { id: string }): TypeBuilder<{}, {}, {}>;
  function struct(name: string, options: { id: string }): StructType<{}, {}>;
  /** Open the session. `connect` takes `ws/host:port`, a `ws://` URL, or a list to try in turn.
   * `wasm` says where the engine comes from when the page can't fetch it next to its glue: a
   * path, a URL, or the bytes of it. */
  function open(options: {
    connect: string | string[];
    baseTopic?: string;
    callTimeout?: number;
    wasm?: BufferSource | URL | string;
  }): Promise<void>;
  function session(): {
    listTopics(options?: { type?: AnyType | string; prefix?: string; timeout?: number }):
      AsyncIterable<{ topic: string; type: string; owner: string }>;
    mirrorUntyped(topic: string): Promise<{ [field: string]: unknown; synq: SynqApi<FieldMap> }>;
  };
  function schemaOf(type: AnyType): JsonSchema;
  function fromSchema<const S extends JsonSchema, const L extends Links = {}>(
    schema: S,
    options?: { links?: L },
  ): TypeBuilder<SchemaFields<S, L>, {}, SchemaCalls<S, L>>;
  type Instance<Ty extends AnyType> = Ty[typeof INSTANCE];
}
