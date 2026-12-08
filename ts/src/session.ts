// The session: the core over a WebSocket, objects and their fields, calls, and the notices that
// drive them.
//
// Everything runs on the page's event loop. Batches go out as soon as the core has them;
// notices are handled in a microtask after the code that caused them, never in the middle of
// it, and signal handlers each run in a microtask of their own.

import type { AnyType, Query } from "./api.js";
import { Core, loadCore } from "./core.js";
import { RpcError, TimeoutError } from "./errors.js";
import {
  Field,
  asField,
  defaultOf,
  isStruct,
  parse,
  settingsOf,
  stringify,
  unbase64,
  unwrap,
  wrap,
  type Describes,
  type Json,
  type StructLike,
} from "./fields.js";
import { fromSchema, type FieldHooks, type RemoteDef, type TypeDef } from "./types.js";

// --- links ------------------------------------------------------------------------------------

/** A link to the object at `topic`, not (yet) mirrored. */
export class Link<Ty extends AnyType = AnyType> {
  declare private readonly linksTo?: Ty;

  constructor(readonly topic: string) {}

  /** The mirror of the object it links to, as `type`. */
  resolve(type: TypeDef): Promise<any> {
    return type.mirror(this.topic);
  }
}

/** A link whose object didn't answer when it was followed. */
export class ObjectNotFound<Ty extends AnyType = AnyType> extends Link<Ty> {
  constructor(
    topic: string,
    private readonly target: TypeDef,
    /** What to do when this placeholder's target turns up after all: put the mirror where the
     * placeholder sits. The binding supplies it when it follows a link. */
    private readonly refill?: () => Promise<unknown>,
  ) {
    super(topic);
  }

  /** Try again, and on success the field this placeholder sits in holds the mirror. */
  rebind(): Promise<any> {
    if (this.refill !== undefined) return this.refill();
    return this.target.mirror(this.topic);
  }
}

// --- the session ------------------------------------------------------------------------------

export interface OpenOptions {
  /** The peer's endpoint, `ws/host:port` (or a `ws://` URL), or a list to try in turn. */
  connect: string | string[];
  /** This page's base topic, for topics starting with `./`. */
  baseTopic?: string;
  /** The default time a remote call may take, in milliseconds. */
  callTimeout?: number;
  /** Where the core's WebAssembly comes from, if not beside its glue. */
  wasm?: BufferSource | URL | string;
}

function url(endpoint: string): string {
  const m = /^(wss?)\/(.*)$/.exec(endpoint);
  return m === null ? endpoint : `${m[1]}://${m[2]}`;
}

function randomBytes(n: number): Uint8Array {
  return crypto.getRandomValues(new Uint8Array(n));
}

type Notice = { kind: string; [k: string]: any };

let current: Session | null = null;

/** One reply to a call: its own bytes, in an encoding of the sender's choosing. A raw remote
 * method yields them; an `afterCall` reads them. */
export class Reply {
  readonly payload: Uint8Array;
  readonly encoding: string;
  readonly attachment: Uint8Array | null;

  constructor(payload: Uint8Array = new Uint8Array(0), options?: { encoding?: string; attachment?: Uint8Array }) {
    this.payload = payload;
    this.encoding = options?.encoding ?? BYTES;
    this.attachment = options?.attachment ?? null;
  }

  /** A reply carrying `value`, encoded the usual way. */
  static encode(value: unknown): Reply {
    return new Reply(session().core.yamlEncode(wrap(value, null)), { encoding: YAML });
  }

  /** The value this reply carries, decoded the usual way. */
  decode(): unknown {
    if (this.encoding !== YAML) {
      throw new TypeError(`a \`${this.encoding}\` sample isn't written the usual way`);
    }
    return unwrapReply(session().core.yamlDecode(this.payload));
  }
}

/** A payload read the usual way: what `Core.yamlDecode` answers with, taken as a value. */
function unwrapReply(text: string): unknown {
  const wrapped = JSON.parse(text) as { value: Json; marks?: { bytes?: (string | number)[][] } };
  return unwrap(wrapped, null, (topic) => new Link(topic));
}

/** The session `synq.open` opened. */
export function session(): Session {
  if (current === null) throw new Error("no session: call synq.open first");
  return current;
}

export async function open(options: OpenOptions): Promise<Session> {
  await loadCore(options.wasm);
  const endpoints = Array.isArray(options.connect) ? options.connect : [options.connect];
  let last: unknown = null;
  for (const endpoint of endpoints) {
    try {
      const s = await Session.connect(url(endpoint), options);
      current?.close();
      current = s;
      return s;
    } catch (e) {
      last = e;
    }
  }
  throw last;
}

export class Session {
  readonly core: Core;
  readonly baseTopic: string | undefined;
  readonly callTimeout: number;
  private readonly socket: WebSocket;
  private readonly types = new Map<TypeDef, number>();
  private readonly objects = new Map<number, ObjectState>();
  private readonly requests = new Map<number, (n: Notice) => void>();
  private readonly mirrors = new Map<string, Promise<any>>();
  private readonly notices: Notice[] = [];
  private draining = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private connected: (() => void) | null = null;

  private constructor(socket: WebSocket, options: OpenOptions) {
    this.socket = socket;
    this.baseTopic = options.baseTopic;
    this.callTimeout = options.callTimeout ?? 10_000;
    this.core = new Core(randomBytes(16), new Uint32Array(randomBytes(4).buffer)[0] & 0x0fffffff, performance.now());
  }

  static connect(address: string, options: OpenOptions): Promise<Session> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(address);
      socket.binaryType = "arraybuffer";
      const s = new Session(socket, options);
      s.connected = () => resolve(s);
      socket.onopen = () => s.flush();
      socket.onerror = () => reject(new Error(`can't connect to ${address}`));
      socket.onclose = () => {
        reject(new Error(`${address} closed the connection`));
        s.core.close(performance.now());
        s.flush();
      };
      socket.onmessage = (event: MessageEvent) => {
        s.core.receive(new Uint8Array(event.data as ArrayBuffer), performance.now());
        s.flush();
      };
    });
  }

  /** This session's zenoh id. */
  get zid(): string {
    return this.core.zid();
  }

  /** Send what the core has, take its notices, and set the timer for its next deadline. */
  flush(): void {
    if (this.socket.readyState === WebSocket.OPEN) {
      for (let batch = this.core.pollOutput(); batch !== undefined; batch = this.core.pollOutput()) {
        this.socket.send(batch as Uint8Array<ArrayBuffer>);
      }
    }
    if (this.connected !== null && this.core.connected()) {
      this.connected();
      this.connected = null;
    }
    for (let n = this.core.pollNotice(); n !== undefined; n = this.core.pollNotice()) {
      this.notices.push(parse(n));
    }
    if (this.notices.length > 0 && !this.draining) {
      this.draining = true;
      queueMicrotask(() => this.drain());
    }
    if (this.timer !== null) clearTimeout(this.timer);
    if (this.core.closed() === undefined) {
      const wait = Math.max(0, this.core.nextDeadline() - performance.now());
      this.timer = setTimeout(() => {
        this.timer = null;
        this.core.tick(performance.now());
        this.flush();
      }, wait);
    }
  }

  private drain(): void {
    this.draining = false;
    for (let n = this.notices.shift(); n !== undefined; n = this.notices.shift()) {
      if ("request" in n) {
        this.requests.get(n.request)?.(n);
        if (n.kind === "ended") this.requests.delete(n.request);
      } else {
        this.objects.get(n.object)?.notice(n);
      }
    }
  }

  /** Run `f` on the core, then flush what it caused. */
  with<R>(f: (core: Core, now: number) => R): R {
    try {
      return f(this.core, performance.now());
    } finally {
      this.flush();
    }
  }

  /** Close every object and the connection. */
  close(): void {
    for (const object of [...this.objects.values()]) object.close();
    this.core.close(performance.now());
    this.flush();
    if (this.timer !== null) clearTimeout(this.timer);
    this.socket.close();
    if (current === this) current = null;
  }

  typeHandle(def: TypeDef): number {
    let handle = this.types.get(def);
    if (handle === undefined) {
      try {
        // `stringify`, not JSON.stringify: an int64 field's default is a bigint, which
        // JSON.stringify refuses to write.
        handle = this.core.addType(stringify(def.schema));
      } catch (e) {
        throw new TypeError(`${def.name}: ${(e as Error).message}`);
      }
      this.types.set(def, handle);
    }
    return handle;
  }

  /** `topic` with a leading `./` under the base topic; an owner's under it always. */
  absolute(topic: string, owner: boolean): string {
    const relative = topic.startsWith("./");
    if (this.baseTopic === undefined) {
      if (relative) throw new Error(`${topic}: a topic starting with ./ needs a baseTopic in synq.open`);
      return topic;
    }
    if (relative) return `${this.baseTopic}/${topic.slice(2)}`;
    return owner ? `${this.baseTopic}/${topic}` : topic;
  }

  register(object: ObjectState): void {
    this.objects.set(object.handle, object);
  }

  unregister(object: ObjectState): void {
    this.objects.delete(object.handle);
  }

  /** Listen for a request's notices until it ends. */
  request(handle: number, listener: (n: Notice) => void): void {
    this.requests.set(handle, listener);
  }

  /** The mirror of `topic` as `type`, shared by every link to it in this session. */
  mirrorFor(type: TypeDef, topic: string): Promise<any> {
    const key = `${type.typeId} ${topic}`;
    let m = this.mirrors.get(key);
    if (m === undefined) {
      m = type.mirror(topic);
      this.mirrors.set(key, m);
      m.catch(() => this.mirrors.delete(key));
    }
    return m;
  }

  /** Every object (of `type`, under `prefix`) as it answers, for up to `timeout` ms. */
  async *listTopics(options: { type?: TypeDef | string; prefix?: string; timeout?: number } = {}): AsyncIterable<{
    topic: string;
    type: string;
    owner: string;
  }> {
    const type = options.type;
    const id = typeof type === "object" ? type.typeId : type !== undefined && type.includes(":") ? type : undefined;
    const name = typeof type === "string" && !type.includes(":") ? type : undefined;
    const found = new Stream<{ topic: string; type: string; owner: string }>();
    const handle = this.with((core, now) => core.discover(options.prefix, id, now));
    const timer = setTimeout(() => found.end(), options.timeout ?? 2000);
    this.request(handle, (n) => {
      if (n.kind === "discovered") {
        if (name === undefined || n.type === name || n.type.endsWith(`.${name}`)) {
          found.push({ topic: n.topic, type: n.type, owner: n.owner });
        }
      } else if (n.kind === "ended") {
        found.end();
      }
    });
    try {
      yield* found;
    } finally {
      clearTimeout(timer);
    }
  }

  /** A mirror of `topic`, typed by the schema its owner serves. */
  async mirrorUntyped(topic: string): Promise<any> {
    const schema = await new Promise<Json>((resolve, reject) => {
      const handle = this.with((core, now) => core.fetchSchema(topic, now));
      this.request(handle, (n) => {
        if (n.kind === "schema") {
          if (n.error !== undefined) reject(new RpcError(n.error.kind, n.error.message));
          else resolve(n.schema);
        } else if (n.kind === "ended" && n.end !== "done") {
          reject(new TimeoutError(`${topic} didn't answer with its schema`));
        }
      });
    });
    return fromSchema(schema).mirror(topic);
  }
}

/** Values handed over as they come, to be taken with `for await`. */
class Stream<T> implements AsyncIterable<T> {
  private readonly items: T[] = [];
  private failure: unknown = null;
  private done = false;
  private wake: (() => void) | null = null;

  push(item: T): void {
    this.items.push(item);
    this.wake?.();
  }

  fail(e: unknown): void {
    this.failure = e;
    this.end();
  }

  end(): void {
    this.done = true;
    this.wake?.();
  }

  async *[Symbol.asyncIterator](): AsyncIterator<T> {
    for (;;) {
      if (this.items.length > 0) {
        yield this.items.shift()!;
      } else if (this.done) {
        if (this.failure !== null) throw this.failure;
        return;
      } else {
        await new Promise<void>((r) => (this.wake = r));
        this.wake = null;
      }
    }
  }
}

// --- objects ----------------------------------------------------------------------------------

/** The description of the field at `path`, `gps/latitude` included. */
function describe(def: TypeDef, path: string): Describes | null {
  let fields: Record<string, Describes> = def.parts.fieldMap;
  let d: Describes | null = null;
  for (const name of path.split("/")) {
    d = fields[name] ?? null;
    if (d === null) return null;
    const f = asField(d);
    const s = isStruct(f) ? f : f instanceof Field && f.kind === "struct" ? (f.item as StructLike) : null;
    fields = s?.fieldMap ?? {};
  }
  return d;
}

function structOf(d: Describes): StructLike | null {
  const f = asField(d);
  if (isStruct(f)) return f;
  return f instanceof Field && f.kind === "struct" ? (f.item as StructLike) : null;
}

/** The hooks a struct was declared with, by member name. A struct read from a schema has none:
 * hooks are this copy's code, and no schema carries them. */
function structHooks(st: StructLike): Record<string, FieldHooks> {
  return (st as { fieldHooks?: Record<string, FieldHooks> }).fieldHooks ?? {};
}

/** The hooks the field at `path` was declared with, `jpeg/data` included: an object's own fields
 * take them from the type, and a struct's field takes them from the struct that holds it. */
function pathHooks(def: TypeDef, path: string): FieldHooks | undefined {
  const names = path.split("/");
  let fields: Record<string, Describes> = def.parts.fieldMap;
  let hooks: Record<string, FieldHooks> = def.parts.hooks;
  for (const [at, name] of names.entries()) {
    const d = fields[name];
    if (d === undefined) return undefined;
    if (at === names.length - 1) return hooks[name];
    const st = structOf(d);
    if (st === null) return undefined;
    fields = st.fieldMap;
    hooks = structHooks(st);
  }
  return undefined;
}

/** The path the core knows a field by. An on-demand field is written here without its `@`, which
 * its key and the core's own path carry: `frame` here is `@frame` there. */
function corePath(def: TypeDef, path: string): string {
  let fields: Record<string, Describes> = def.parts.fieldMap;
  const chunks: string[] = [];
  for (const name of path.split("/")) {
    const d = fields[name] ?? null;
    if (d === null) return path;
    chunks.push(settingsOf(d).onDemand ? `@${name}` : name);
    fields = structOf(d)?.fieldMap ?? {};
  }
  return chunks.join("/");
}

/** The name this copy uses for a path the core named: each chunk without its leading `@`. */
function memberPath(path: string): string {
  return path
    .split("/")
    .map((chunk) => chunk.replace(/^@/, ""))
    .join("/");
}

type Listener = (...args: any[]) => unknown;

/** Run each, in a microtask of its own, so none runs in the middle of other code. */
function signal(listeners: Iterable<Listener>, ...args: unknown[]): void {
  for (const l of listeners) {
    queueMicrotask(() => {
      const r = l(...args);
      if (r instanceof Promise) r.catch((e) => queueMicrotask(() => { throw e; }));
    });
  }
}

/** An open object: an owner or a mirror, its fields' values, and who listens to them. */
class ObjectState {
  readonly values: Record<string, unknown> = {};
  readonly instance: any;
  private readonly signals = new Map<string, Set<Listener>>();
  private readonly every = new Set<Listener>();
  private readonly aliveListeners = new Set<Listener>();
  private readonly badData = new Set<Listener>();
  private readonly listeners = new Set<Listener>();
  /** Owner callbacks running, so setting the watched field inside one doesn't run it again. */
  private readonly running = new Set<string>();
  /** Inside a mirror callback: what it sets changes only this copy. */
  private local = false;
  /** Storing a value this copy already has, so its struct proxies don't publish it again. */
  private storing = false;
  /** Building a new owner: the values it starts with are set, not changed, so no callback runs. */
  constructing = false;
  private pendingLinks: Promise<unknown>[] = [];
  alive = false;
  closed = false;
  rehydrated: ((complete: boolean) => void) | null = null;
  /** Why a state fetch was refused about this object itself, when it was (see `sr_rehydrate`). */
  refused: string | null = null;

  constructor(
    readonly session: Session,
    readonly def: TypeDef,
    readonly handle: number,
    readonly topic: string,
    readonly owner: boolean,
    readonly followLinks: boolean,
  ) {
    this.instance = Object.create(prototypeOf(def));
    Object.defineProperty(this.instance, "synq", { value: this.api(), enumerable: false });
    for (const [name, d] of Object.entries(def.parts.fieldMap)) {
      this.values[name] = this.watch(name, defaultOf(d), d);
    }
    session.register(this);
  }

  /** A struct value that publishes its fields as they're set, unless frozen. */
  private watch(path: string, value: unknown, d: Describes): unknown {
    const s = structOf(d);
    if (s === null || value === null || value === undefined || typeof value !== "object") return value;
    const fields = value as Record<string, unknown>;
    for (const [k, sub] of Object.entries(s.fieldMap)) {
      fields[k] = this.watch(`${path}/${k}`, fields[k] ?? defaultOf(sub), sub);
    }
    if (s.isFrozen) return Object.freeze(fields);
    return new Proxy(fields, {
      set: (target, key, v) => {
        // A value this copy already has is stored straight in: publishing it again would come
        // back as another write, and the two copies would answer each other forever.
        if (this.storing || typeof key !== "string" || !(key in s.fieldMap)) {
          return Reflect.set(target, key, v);
        }
        this.set(`${path}/${key}`, v);
        return true;
      },
    });
  }

  get(name: string): unknown {
    return this.values[name];
  }

  /** Set a field, or a struct's field by its path: on an owner it's published, on a mirror
   * written to the owner, and inside a mirror callback only this copy changes. */
  set(path: string, value: unknown): void {
    const d = describe(this.def, path);
    if (d === null) throw new TypeError(`${this.def.name} has no field \`${path}\``);
    // An on-demand field travels only while a mirror holds a subscription, and the core counts
    // them: an owner that writes one with nobody listening keeps the value for the next subscriber.
    const hooks = this.fieldHooks(path);
    let changed = true;
    if (hooks === undefined) {
      if (!settingsOf(d).skipSync) {
        const text = wrap(value, d);
        const key = corePath(this.def, path);
        changed = this.session.with((core, now) =>
          this.local ? core.setFieldLocal(this.handle, key, text, now) : core.setField(this.handle, key, text, now),
        );
      }
    } else if (hooks.beforeSend !== undefined && !this.local && !settingsOf(d).skipSync) {
      // A hooked field publishes nothing by itself: its own code sends the sample, and an
      // assignment that sends nothing changes this copy alone.
      this.sendHooked(path, value, hooks.beforeSend);
    }
    this.store(path, value, d);
    if (changed) this.changed(path);
  }

  /** The hooks the field at `path` was declared with, at any depth: see `pathHooks`. */
  private fieldHooks(path: string): FieldHooks | undefined {
    return pathHooks(this.def, path);
  }

  /** What a hook is given as `self`: the object for its own fields, and the struct for one of
   * those fields - which is what Python's `<field>_before_send` on a sub-dataclass gets. */
  private hookSelf(path: string): unknown {
    const names = path.split("/");
    names.pop();
    let holder: any = this.instance;
    for (const name of names) holder = holder?.[name];
    return holder;
  }

  /** Publish a hooked field's write. `beforeSend` gets the value and a sample it sends exactly once,
   * as bytes of its own encoding or written the usual way, with whatever QoS and attachment the
   * call names. What the hook sends is all that goes out. */
  private sendHooked(
    path: string,
    value: unknown,
    beforeSend: (self: any, value: unknown, sample: unknown) => void,
  ): void {
    const d = describe(this.def, path) as Describes;
    const key = corePath(this.def, path);
    const out: ((core: Core, now: number) => void)[] = [];
    let open = true;
    const once = () => {
      if (!open) throw new TypeError(`only a beforeSend sends its sample, once: ${path}`);
      open = false;
    };
    const sample = {
      payload: new Uint8Array(0),
      encoding: "",
      decode: (): unknown => {
        throw new TypeError("only an afterReceive is given a sample to read");
      },
      send: (
        payload: Uint8Array,
        options?: {
          encoding?: string;
          attachment?: Uint8Array;
          qos?: { priority: string };
          reliability?: { reliable: boolean };
        },
      ) => {
        once();
        const encoding = options?.encoding ?? BYTES;
        const attachment = options?.attachment ?? null;
        const [priority, reliable] = qosOf(options);
        out.push((core, now) =>
          core.sendRaw(this.handle, key, payload, encoding, attachment, priority, reliable, now),
        );
      },
      sendValue: (
        v: unknown,
        options?: { attachment?: Uint8Array; qos?: { priority: string }; reliability?: { reliable: boolean } },
      ) => {
        once();
        const text = wrap(v, d);
        const attachment = options?.attachment ?? null;
        const [priority, reliable] = qosOf(options);
        out.push((core, now) =>
          core.sendValue(this.handle, key, text, attachment, priority, reliable, now),
        );
      },
    };
    beforeSend(this.hookSelf(path), value, sample);
    if (open) throw new TypeError(`${path}_beforeSend returned without sending`);
    this.session.with((core, now) => {
      for (const op of out) op(core, now);
    });
  }

  /** Read a sample that arrived with its own encoding: its `afterReceive` makes the value this copy
   * holds. `sample.decode()` reads one written the usual way. */
  private readRaw(
    path: string,
    raw: { payload: string; encoding: string; attachment?: string },
    d: Describes,
    afterReceive: ((self: any, sample: unknown) => unknown) | undefined,
  ): unknown {
    // A raw notice only arrives for a field this copy asked for raw, which needs `afterReceive`, so
    // this is the bug's wording rather than a case a test reaches.
    if (afterReceive === undefined) {
      throw new TypeError(`a \`${raw.encoding}\` sample, and this copy has no \`afterReceive\` to read it`);
    }
    const payload = unbase64(raw.payload);
    const sample = {
      payload,
      encoding: raw.encoding,
      ...(raw.attachment === undefined ? {} : { attachment: unbase64(raw.attachment) }),
      decode: (): unknown => {
        if (raw.encoding !== YAML) {
          throw new TypeError(`a \`${raw.encoding}\` sample isn't written the usual way`);
        }
        return this.decodeText(path, this.session.with((core) => core.yamlDecode(payload)), d);
      },
    };
    return afterReceive(this.hookSelf(path), sample);
  }

  private store(path: string, value: unknown, d: Describes): void {
    const names = path.split("/");
    const last = names.pop()!;
    let holder: Record<string, unknown> = this.values;
    for (const n of names) holder = holder[n] as Record<string, unknown>;
    const watched = this.watch(path, value, d);
    this.storing = true;
    try {
      if (holder === this.values) {
        this.values[last] = watched;
      } else {
        Reflect.set(holder, last, watched);
      }
    } finally {
      this.storing = false;
    }
  }

  /** After a field changed: owner callbacks, then signals. */
  private changed(path: string): void {
    if (this.constructing) return;
    const field = path.split("/")[0];
    if (this.owner) this.callbacks(this.def.parts.onOwner, field);
    signal(this.signals.get(field) ?? [], this.values[field]);
    signal(this.every, field, this.values[field]);
  }

  /** Run the callbacks watching `field`. Each gets the object and which field changed: it reads the
   * new value off the object, so what an earlier callback left there is what the next one sees. */
  private callbacks(list: readonly { name: string; fields: string[]; fn: Listener }[], field: string): void {
    for (const cb of list) {
      if (!cb.fields.includes(field) || this.running.has(cb.name)) continue;
      this.running.add(cb.name);
      try {
        cb.fn(this.instance, { triggerField: field });
      } finally {
        this.running.delete(cb.name);
      }
    }
  }

  private link = (topic: string, target: TypeDef | null): unknown => {
    if (target === null || !this.followLinks || this.owner) return new Link(topic);
    return { pending: topic, target };
  };

  /** A value that arrived, decoded: a followed link is mirrored, the field keeping its old
   * value until the mirror has its state. */
  private decode(path: string, n: Notice, d: Describes): unknown {
    return this.decodeValue(
      path,
      n as unknown as { value: Json; marks?: { bytes?: (string | number)[][] } },
      d,
    );
  }

  /** A payload read the usual way: the text `Core.yamlDecode` answers with, taken as a value. */
  private decodeText(path: string, text: string, d: Describes): unknown {
    return this.decodeValue(
      path,
      JSON.parse(text) as { value: Json; marks?: { bytes?: (string | number)[][] } },
      d,
    );
  }

  private decodeValue(
    path: string,
    envelope: { value: Json; marks?: { bytes?: (string | number)[][] } },
    d: Describes,
  ): unknown {
    const follows: { path: string; topic: string; target: TypeDef }[] = [];
    const value = unwrap(envelope, d, (topic, target) => {
      const v = this.link(topic, target);
      if (v instanceof Link) return v;
      follows.push({ path, topic, target: target! });
      return new Link(topic);
    });
    // A plain link field that already holds an object keeps it while the new target is fetched:
    // a reader never sees the field drop to a bare link between the two.
    const previous = path.includes("/") ? undefined : this.values[path];
    const holds = previous !== undefined && (previous instanceof ObjectNotFound || !(previous instanceof Link));
    if (follows.length === 1 && value instanceof Link && holds) {
      this.follow(follows[0].path, follows[0].topic, follows[0].target, previous, true);
      return previous;
    }
    const atRoot = value instanceof Link && follows.length === 1 && follows[0].topic === (value as Link).topic;
    for (const f of follows) this.follow(f.path, f.topic, f.target, value, atRoot);
    return value;
  }

  /**
   * Mirror the target of a link, then put it where the link was read.
   *
   * `kept` is what the copy holds while this runs: the field's own value for a plain link field,
   * and the value holding the link for one inside a struct or a collection. A newer write than
   * `kept` means something arrived first, and that stands.
   */
  private follow(path: string, topic: string, target: TypeDef, kept: unknown, atRoot: boolean): void {
    const field = path.split("/")[0];
    /** Put what was fetched where the link was read, and tell whoever watches the field. */
    const place = (value: unknown): void => {
      if (this.closed) return;
      if (atRoot) this.values[field] = value;
      else replaceLink(this.values[field], topic, value);
      signal(this.signals.get(field) ?? [], this.values[field]);
      signal(this.every, field, this.values[field]);
    };
    /** `kept` still stands: nothing newer has been written to the field since this follow began. */
    const current = () => !atRoot || this.values[field] === kept;
    const p = this.session
      .mirrorFor(target, topic)
      .then(
        (mirror) => {
          if (current()) place(mirror);
        },
        (error: unknown) => {
          // Nobody answers: the field holds the placeholder, and `rebind` fills it in.
          const gone = new ObjectNotFound(topic, target, async () => {
            const again = await this.session.mirrorFor(target, topic);
            place(again);
            return again;
          });
          if (current()) place(gone);
          // An owner that refused the state says why: that is bad data about this field, so it is
          // reported here rather than on the object that never opened.
          const why = (error as { refused?: string }).refused;
          if (why !== undefined) this.emitBadData(path, why);
        },
      );
    this.pendingLinks.push(p);
  }

  /** Wait for the links followed so far. */
  async linksFollowed(): Promise<void> {
    while (this.pendingLinks.length > 0) {
      const pending = this.pendingLinks;
      this.pendingLinks = [];
      await Promise.all(pending);
    }
  }

  notice(n: Notice): void {
    switch (n.kind) {
      case "incoming": {
        // The core names an on-demand field by its key, `@frame`; this copy writes it as `frame`.
        const at = memberPath(n.path);
        const d = describe(this.def, at);
        if (d === null) return;
        const hooks = this.fieldHooks(at);
        let value: unknown;
        if (n.raw !== undefined) {
          // A value that came with its own encoding goes to the field's `afterReceive`, which makes
          // of it whatever this copy holds. Nothing read is applied: it's reported, as a value that
          // didn't fit is.
          try {
            value = this.readRaw(
              at,
              n.raw as { payload: string; encoding: string; attachment?: string },
              d,
              hooks?.afterReceive,
            );
          } catch (e) {
            this.emitBadData(at, `${at} is no value this copy can read: ${(e as Error).message}`);
            return;
          }
        } else {
          value = this.decode(at, n, d);
        }
        let changed = true;
        if (n.raw === undefined && hooks === undefined) {
          const text = stringify({ value: n.value, ...(n.marks !== undefined ? { marks: n.marks } : {}) } as Json);
          // Apply in place, owner or mirror. A peer that could hear the write already has it, so no
          // process puts it out again; what an owner's callbacks change publishes through the normal
          // path, as Python's `_synq_incoming` does.
          changed = this.session.with((core, now) => core.setFieldLocal(this.handle, n.path, text, now));
        }
        // A hooked field holds the sample its own code sent, which only the sender keeps, so a value
        // read by `afterReceive` goes straight into this copy.
        this.store(at, value, d);
        if (!changed && n.origin !== "rehydrate") return;
        const field = at.split("/")[0];
        if (!this.owner) {
          this.local = true;
          try {
            this.callbacks(this.def.parts.onMirror, field);
          } finally {
            this.local = false;
          }
          signal(this.signals.get(field) ?? [], this.values[field]);
          signal(this.every, field, this.values[field]);
        } else {
          this.changed(at);
        }
        return;
      }
      case "badData":
        // An empty path is about the object, not one field: what was refused was its state.
        if (n.path === "") this.refused = n.reason;
        this.emitBadData(memberPath(n.path), n.reason);
        return;
      case "rehydrated":
        // An incomplete fetch is no answer: the core fetches again once the owner appears.
        if (n.complete) {
          this.rehydrated?.(true);
          this.rehydrated = null;
        }
        return;
      case "alive":
        this.alive = n.alive;
        signal(this.aliveListeners, n.alive);
        return;
      case "listeners":
        signal(this.listeners, memberPath(n.path), n.listening);
        return;
      case "call":
        void this.answer(n);
        return;
    }
  }

  private emitBadData(path: string, reason: string): void {
    signal(this.badData, path, reason);
  }

  /** Answer a call with the method's code: one reply, or one per value of a stream. */
  private async answer(n: Notice): Promise<void> {
    const remote = this.def.parts.remotes[n.method];
    const send = (f: (core: Core, now: number) => void) => this.session.with(f);
    try {
      if (remote?.run === undefined) throw new TypeError(`${this.def.name}.${n.method} has no code here`);
      const params = { isStruct: true, name: n.method, fieldMap: remote.params, isFrozen: true, tag: "" } as StructLike;
      const query = this.queryOf(n);
      if (remote.raw) {
        // The core hands a raw method the sample and nothing else: arguments written the usual way
        // are inside that sample, and this copy reads them itself.
        const given =
          query.payload !== null && query.encoding === YAML
            ? (JSON.parse(this.session.core.yamlDecode(query.payload)) as { value: Json }).value
            : {};
        const args = argsWithDefaults(remote, { ...(given as Record<string, unknown>), ...n.keyArgs });
        for await (const r of remote.run(this.instance, query, args) as AsyncIterable<Reply>) {
          if (!(r instanceof Reply)) {
            throw new TypeError(`${this.def.name}.${n.method} yields \`Reply\` objects, not ${typeof r}`);
          }
          send((core, now) => core.replyRaw(n.query, r.payload, r.encoding, r.attachment ?? undefined, now));
        }
        send((core, now) => core.finish(n.query, now));
        return;
      }
      const given = unwrap(n.args, params, (topic) => new Link(topic)) as Record<string, unknown>;
      const args = argsWithDefaults(remote, { ...given, ...n.keyArgs });
      const result = remote.run(this.instance, args, query);
      if (remote.stream) {
        for await (const value of result as AsyncIterable<unknown>) {
          const text = wrap(value, remote.returns);
          send((core, now) => core.reply(n.query, text, now));
        }
      } else {
        const text = wrap(await result, remote.returns);
        send((core, now) => core.reply(n.query, text, now));
      }
      send((core, now) => core.finish(n.query, now));
    } catch (e) {
      const error = e as Error;
      // `name`, not the constructor's: a minified bundle renames classes but leaves Error.name.
      const kind = typeof error?.name === "string" && error.name ? error.name : "Error";
      send((core, now) => core.replyError(n.query, kind, String(error?.message ?? e), now));
    }
  }

  /** What a call carries besides its arguments: zenoh's selector parameters, and the sample sent
   * with the query. A method that names no `query` parameter never sees it. */
  private queryOf(n: Notice): Query {
    const sample = n.payload;
    return {
      key: n.key,
      parameters: parameters(n.parameters),
      payload: sample === undefined || sample === null ? null : unbase64(sample.payload),
      encoding: sample?.encoding ?? "",
      attachment: sample?.attachment === undefined || sample.attachment === null ? null : unbase64(sample.attachment),
    };
  }

  /** Call a remote method: on a mirror over the network, on the owner its own code. */
  call(remote: RemoteDef, given: Record<string, unknown> = {}): any {
    if (this.owner) {
      if (remote.raw) {
        throw new TypeError(`${this.def.name}.${remote.name} is a raw remote method: only a query can call it`);
      }
      if (remote.run === undefined) throw new TypeError(`${this.def.name}.${remote.name} has no code here`);
      const result = remote.run(this.instance, argsWithDefaults(remote, given), null);
      return remote.stream ? toAsyncIterable(result) : Promise.resolve(result);
    }
    const replies = new Stream<unknown>();
    const started = this.startCall(remote, given, (n) => {
      if (n.kind === "reply") {
        if (n.error !== undefined) replies.fail(new RpcError(n.error.kind, n.error.message));
        else replies.push(this.readReply(remote, n.ok));
      } else if (n.kind === "ended") {
        if (n.end === "cutShort" && !remote.stream) {
          replies.fail(new TimeoutError(`${this.topic}: ${remote.name} got no answer`));
        }
        replies.end();
      }
    });
    // An `afterCall` takes the replies as samples and makes the values the caller sees.
    const out = started.then(() => (remote.afterCall === undefined ? replies : this.fold(remote, replies)));
    if (remote.stream) {
      // A caller that walks none of a stream must not leave its failure unhandled.
      out.catch(() => undefined);
      return (async function* () {
        yield* await out;
      })();
    }
    return out.then(async (values) => {
      const got: unknown[] = [];
      for await (const value of values as AsyncIterable<unknown>) got.push(value);
      if (got.length > 1) throw new Error(`expected one result, got ${got.length}`);
      // A method that answers once leaves this line to reach only when the core cuts a reply short
      // without saying why: the caller then needs the same words as for an object that never answered.
      if (got.length === 0) throw new TimeoutError(`${this.topic}: ${remote.name} got no answer`);
      return got[0];
    });
  }

  /** Send the call, through a `beforeCall` if the type declares one: it chooses the sample, once. */
  private startCall(remote: RemoteDef, given: Record<string, unknown>, onNotice: (n: Notice) => void): Promise<void> {
    const options = (extra: Record<string, unknown>): string =>
      JSON.stringify({ timeout: remote.timeout ?? this.session.callTimeout, raw: true, ...extra });
    const sendArgs = (args: Record<string, unknown>): void => {
      const present = Object.fromEntries(Object.entries(args).filter(([, v]) => v !== undefined));
      const params = { isStruct: true, name: remote.name, fieldMap: remote.params, isFrozen: true, tag: "" } as StructLike;
      const text = wrap(present, { ...params, fieldMap: pick(remote.params, present) });
      const handle = this.session.with((core, now) => core.call(this.handle, remote.name, text, options({}), now));
      this.session.request(handle, onNotice);
    };
    if (remote.beforeCall === undefined) {
      sendArgs(argsWithDefaults(remote, given));
      return Promise.resolve();
    }
    return (async () => {
      const bound = argsWithDefaults(remote, given);
      let sent = false;
      const once = (): void => {
        if (sent) throw new Error("a beforeCall sends its call once");
        sent = true;
      };
      // The method's key template picks which of the arguments travel in the key itself.
      const keyArgs = (): string => {
        const keys: Record<string, string> = {};
        for (const name of placeholders(remote.key)) {
          if (bound[name] !== undefined) keys[name] = String(bound[name]);
        }
        return JSON.stringify(keys);
      };
      await remote.beforeCall!(this.instance, {
        sendArgs: async (args: Record<string, unknown>): Promise<void> => {
          once();
          sendArgs(args);
        },
        send: async (sample?: SendOptions): Promise<void> => {
          once();
          const handle = this.session.with((core, now) =>
            core.callRaw(
              this.handle,
              remote.name,
              keyArgs(),
              sample?.payload ?? new Uint8Array(0),
              sample?.encoding ?? BYTES,
              sample?.attachment ?? undefined,
              options({ parameters: formatParameters(sample?.parameters) }),
              now,
            ),
          );
          this.session.request(handle, onNotice);
        },
      }, bound);
      if (!sent) throw new Error(`${remote.name}'s beforeCall returned without sending the call`);
    })();
  }

  /** One reply as this copy reads it: a value, or the sample itself for an `afterCall` to read. */
  private readReply(remote: RemoteDef, ok: Json): unknown {
    const raw = (ok as { raw?: { payload: string; encoding: string; attachment?: string } }).raw;
    if (raw === undefined) return unwrap(ok as any, remote.returns, (topic) => new Link(topic));
    const payload = unbase64(raw.payload);
    const attachment = raw.attachment === undefined ? null : unbase64(raw.attachment);
    if (remote.afterCall !== undefined) {
      return new Reply(payload, { encoding: raw.encoding, attachment: attachment ?? undefined });
    }
    // Bytes in an encoding of the sender's own are no value: the caller reads them as they are.
    if (raw.encoding !== YAML) return payload;
    const wrapped = JSON.parse(this.session.core.yamlDecode(payload)) as {
      value: Json;
      marks?: { bytes?: (string | number)[][] };
    };
    return unwrap(wrapped, remote.returns, (topic) => new Link(topic));
  }

  /** What an `afterCall` makes of the replies this call got. */
  private async *fold(remote: RemoteDef, replies: Stream<unknown>): AsyncIterable<unknown> {
    for await (const value of remote.afterCall!(this.instance, replies as AsyncIterable<Reply>)) yield value;
  }

  private api(): object {
    const state = this;
    return {
      get topic() {
        return state.topic;
      },
      get alive() {
        // An object owned here answers for its topic, closed or not. A copy this session closed
        // reaches nothing, so it answers for nothing (#13d5bd1).
        return state.owner || (!state.closed && state.alive);
      },
      on(field: string | Listener, cb?: Listener): () => void {
        const [set, l] = typeof field === "function" ? [state.every, field] : [state.listenersOf(field), cb!];
        set.add(l);
        return () => set.delete(l);
      },
      onAlive: (cb: Listener) => state.subscribeTo(state.aliveListeners, cb),
      onBadData: (cb: Listener) => state.subscribeTo(state.badData, cb),
      onListeners: (cb: Listener) => state.subscribeTo(state.listeners, cb),
      hasListeners: (field?: string) =>
        state.session.core.hasListeners(state.handle, field === undefined ? undefined : corePath(state.def, field)),
      subscribe: async (path: string) => {
        // The core knows the field by its key: an on-demand one carries the `@` its member name omits.
        const key = corePath(state.def, path);
        state.session.with((core, now) => core.subscribe(state.handle, key, now));
        return () => state.session.with((core, now) => core.unsubscribe(state.handle, key, now));
      },
      close: async () => state.close(),
    };
  }

  private listenersOf(field: string): Set<Listener> {
    let set = this.signals.get(field);
    if (set === undefined) {
      set = new Set();
      this.signals.set(field, set);
    }
    return set;
  }

  private subscribeTo(set: Set<Listener>, cb: Listener): () => void {
    set.add(cb);
    return () => set.delete(cb);
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.rehydrated?.(false);
    this.session.with((core, now) => core.closeObject(this.handle, now));
    this.session.unregister(this);
  }
}

function pick(params: Record<string, Describes>, given: Record<string, unknown>): Record<string, Describes> {
  return Object.fromEntries(Object.keys(given).map((k) => [k, params[k] ?? new Field("any")]));
}

function argsWithDefaults(remote: RemoteDef, given: Record<string, unknown>): Record<string, unknown> {
  const args: Record<string, unknown> = {};
  for (const [name, d] of Object.entries(remote.params)) {
    args[name] = given[name] !== undefined ? given[name] : defaultOf(d);
  }
  return args;
}

/** What a `beforeCall` sends the call with: the query's own sample. */
type SendOptions = {
  payload?: Uint8Array;
  /** zenoh's selector parameters, as text or by name. */
  parameters?: string | Record<string, string>;
  encoding?: string;
  attachment?: Uint8Array | null;
};

/** zenoh's selector parameters, from text or a mapping by name. */
function formatParameters(textOrMap: string | Record<string, string> | undefined): string {
  if (textOrMap === undefined) return "";
  if (typeof textOrMap === "string") return textOrMap;
  return Object.entries(textOrMap)
    .map(([k, v]) => `${k}=${v}`)
    .join(";");
}

/** The names a method's key template leaves open: `{path}`, and `{rest:**}` for the whole tail. */
function placeholders(key: string | undefined): string[] {
  if (key === undefined) return [];
  return [...key.matchAll(/\{([^{}:]+)(?::\*\*)?\}/g)].map((m) => m[1]);
}

function parameters(text: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const part of text.split(";")) {
    if (part === "") continue;
    const at = part.indexOf("=");
    out.set(at < 0 ? part : part.slice(0, at), at < 0 ? "" : part.slice(at + 1));
  }
  return out;
}

async function* toAsyncIterable(result: Iterable<unknown> | AsyncIterable<unknown>): AsyncIterable<unknown> {
  yield* result as AsyncIterable<unknown>;
}

/** Replace a link inside a collection or struct, once it's followed. A placeholder whose target
 * didn't answer is replaced too, so `rebind` can put a mirror in the same place. */
function replaceLink(holder: unknown, topic: string, resolved: unknown): void {
  if (holder === null || typeof holder !== "object") return;
  const entries: [unknown, unknown][] = Array.isArray(holder)
    ? holder.map((v, i) => [i, v])
    : Object.entries(holder as object);
  for (const [k, v] of entries) {
    if (v instanceof Link && v.topic === topic) {
      (holder as Record<string, unknown>)[k as string] = resolved;
    } else {
      replaceLink(v, topic, resolved);
    }
  }
}

// --- instances --------------------------------------------------------------------------------

const prototypes = new WeakMap<TypeDef, object>();
const states = new WeakMap<object, ObjectState>();

function stateOf(instance: object): ObjectState {
  return states.get(instance)!;
}

/** The members of a type's objects: its fields, properties, methods and remote methods. */
function prototypeOf(def: TypeDef): object {
  let proto = prototypes.get(def);
  if (proto !== undefined) return proto;
  proto = {};
  for (const name of Object.keys(def.parts.fieldMap)) {
    Object.defineProperty(proto, name, {
      get(this: object) {
        return stateOf(this).get(name);
      },
      set(this: object, value: unknown) {
        stateOf(this).set(name, value);
      },
      enumerable: true,
    });
  }
  for (const [name, get] of Object.entries(def.parts.properties)) {
    Object.defineProperty(proto, name, {
      get(this: object) {
        return get(this);
      },
    });
  }
  for (const [name, fn] of Object.entries(def.parts.methods)) {
    Object.defineProperty(proto, name, {
      value(this: object, args: unknown) {
        return fn(this, args);
      },
    });
  }
  for (const [name, remote] of Object.entries(def.parts.remotes)) {
    Object.defineProperty(proto, name, {
      value(this: object, args?: Record<string, unknown>) {
        return stateOf(this).call(remote, args);
      },
    });
  }
  // `await using obj = await Type.own(...)`: closed at the end of the block, since JavaScript
  // can't tell SpiriSynq when nothing refers to the object any more.
  Object.defineProperty(proto, Symbol.asyncDispose, {
    async value(this: object) {
      stateOf(this).close();
    },
  });
  prototypes.set(def, proto);
  return proto;
}

export async function ownObject(def: TypeDef, topic: string, values: Record<string, unknown>): Promise<any> {
  const s = session();
  if (def.given !== null && Object.keys(def.parts.remotes).length > 0) {
    throw new TypeError(
      `${def.name} was built from its schema, so it has no code to answer its remote methods: only the project that declared it can own one`,
    );
  }
  for (const name of Object.keys(values)) {
    if (!(name in def.parts.fieldMap)) throw new TypeError(`${def.name} has no field \`${name}\``);
  }
  const full = s.absolute(topic, true);
  const options = objectOptions(def);
  const handle = s.with((core, now) => core.createOwner(full, s.typeHandle(def), options, now));
  const state = new ObjectState(s, def, handle, full, true, false);
  states.set(state.instance, state);
  state.constructing = true;
  for (const name of Object.keys(def.parts.fieldMap)) {
    const value = name in values ? values[name] : state.values[name];
    if (value !== undefined) state.set(name, value);
  }
  state.constructing = false;
  return state.instance;
}

export async function mirrorObject(def: TypeDef, topic: string, followLinks: boolean): Promise<any> {
  const s = session();
  const full = s.absolute(topic, false);
  const options = objectOptions(def);
  const handle = s.with((core, now) => core.createMirror(full, s.typeHandle(def), options, now));
  const state = new ObjectState(s, def, handle, full, false, followLinks);
  states.set(state.instance, state);
  const complete = await new Promise<boolean>((resolve) => {
    const timer = setTimeout(() => resolve(false), s.callTimeout);
    // Once the answer is in, the timeout has nothing left to do.
    state.rehydrated = (done: boolean) => {
      clearTimeout(timer);
      resolve(done);
    };
  });
  if (!complete) {
    const why = state.refused;
    state.close();
    // Refused is not the same as unanswered: the owner said why, and that reason goes to whoever
    // asked for this object.
    if (why !== null) throw new TimeoutError(`${full}: ${why}`, why);
    throw new TimeoutError(`${full}: no ${def.name} answered with its state`);
  }
  await state.linksFollowed();
  return state.instance;
}

/** The core's options for a type's fields: their settings. */
/** The encoding a value travels in when nothing else was chosen (rust/spirisynq-core/src/wire.rs). */
const YAML = "application/yaml";

/** How a sample of plain bytes is encoded when its `beforeSend` names none. */
const BYTES = "zenoh/bytes";

/** The QoS a sample's options name for this one value: either half may be left out, and what's
 * left out stays the field's. */
interface SampleQos {
  readonly qos?: { readonly priority: string };
  readonly reliability?: { readonly reliable: boolean };
}

function qosOf(o: SampleQos | undefined): [string | null, boolean | null] {
  return [o?.qos?.priority ?? null, o?.reliability?.reliable ?? null];
}

function objectOptions(def: TypeDef): string {
  const fields: Record<string, object> = {};
  const add = (prefix: string, map: Record<string, Describes>, hooks: Record<string, FieldHooks>) => {
    for (const [name, d] of Object.entries(map)) {
      const s = settingsOf(d);
      const key = `${prefix}${s.onDemand ? "@" : ""}${name}`;
      if (s.skipSync) continue;
      const field: { [k: string]: unknown } = {
        priority: s.priority,
        reliable: s.reliable,
        ignoreIncoming: s.ignoreIncoming,
        lazy: s.lazy,
      };
      // A field with `afterReceive` gets the sample as it arrived, in whatever encoding its sender
      // chose, rather than a value the core decoded. This holds at any depth: the core knows a
      // struct's fields by their path, `jpeg/data`, and so does its struct's hook.
      if (hooks[name]?.afterReceive !== undefined) field.raw = true;
      fields[key] = field;
      const st = structOf(d);
      if (st !== null && !st.isFrozen) add(`${key}/`, st.fieldMap, structHooks(st));
    }
  };
  add("", def.parts.fieldMap, def.parts.hooks);
  const out: { [k: string]: unknown } = { fields };
  // A raw remote method reads the query's sample itself, in whatever encoding the caller chose, so
  // the core hands it over instead of decoding it as arguments.
  const rawMethods = Object.values(def.parts.remotes)
    .filter((m) => m.raw)
    .map((m) => m.name);
  if (rawMethods.length > 0) out.rawMethods = rawMethods;
  return JSON.stringify(out);
}
