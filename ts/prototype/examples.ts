// The guide's TypeScript examples, against the prototype's types. Compiled with --strict:
// every example must compile, and every line under @ts-expect-error must not.
import { Link, ObjectNotFound, qos, Reply, synq, t, wasm } from "./spirisynq";

declare const charger: { setLimit(percent: number): void };
declare function updateGauge(value: number): void;
declare function openFile(root: string, path: string): Promise<Blob>;
declare function listDir(root: string, path: string): string[];
declare function writeAt(root: string, path: string, offset: number, data: Uint8Array): void;
declare function inflate(data: Uint8Array | null): Promise<Uint8Array>;
declare function deflate(data: Uint8Array): Promise<Uint8Array>;
declare const device: {
  capture(quality: number): Promise<{ taken_at: number; chunks(size: number): AsyncIterable<Uint8Array> }>;
};

// --- getting started ----------------------------------------------------------------------

export const Counter = synq
  .type("Counter", { id: "d6a1f9c4-2e7b-4b83-a5d0-8c3e6f1b9a27:1" })
  .fields({ value: t.int() })
  .remote("reset", {
    params: { to: t.int().default(0) },
    returns: t.int(),
    run(self, { to }) {
      self.value = to;
      return self.value;
    },
  });
export type Counter = synq.Instance<typeof Counter>;

async function gettingStarted() {
  await synq.open({ connect: "ws/robot1.local:10000", baseTopic: "dashboard" });
  const counter = await Counter.own("./counter");
  console.log(`Publishing on: ${counter.synq.topic}`);
  counter.value += 1;
  const mirror = await Counter.mirror("myhost/counter");
  const zero: number = await mirror.reset({ to: 0 });
  await mirror.reset(); // `to` has a default
  const off: () => void = mirror.synq.on("value", (value) => console.log(value.toFixed()));
  off();
  console.log(mirror.synq.alive);
  {
    await using owned = await Counter.own("./counter");
    owned.value = zero;
  }
  // @ts-expect-error: a string isn't an int
  mirror.value = "one";
  // @ts-expect-error: no such field
  mirror.synq.on("nothing", () => {});
  // @ts-expect-error: `to` is an int
  await mirror.reset({ to: "0" });
  for await (const found of synq.session().listTopics({ type: Counter })) {
    console.log(found.topic, found.type, found.owner);
  }
}

// --- methods and properties ---------------------------------------------------------------

export const Battery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    charge_mah: t.float(),
    capacity_mah: t.float().default(5000),
    current_a: t.float(),
    peak_current_a: t.float(),
    smoothed_current_a: t.float(),
    charge_limit_percent: t.int().default(100),
  })
  .property("percent", (self) => (100 * self.charge_mah) / self.capacity_mah)
  .method("minutes_left", (self, { draw_a }: { draw_a: number }) =>
    (self.charge_mah / 1000 / draw_a) * 60,
  )
  // A later member sees the earlier ones on `self`.
  .property("nearly_empty", (self) => self.percent < 10)
  .onOwner("track_peak", "current_a", (self, value) => {
    if (value > self.peak_current_a) self.peak_current_a = value;
  })
  .onMirror("smooth_current", "current_a", (self, value) => {
    self.smoothed_current_a = 0.9 * self.smoothed_current_a + 0.1 * value;
  })
  .remote("set_charge_limit", {
    params: { percent: t.int() },
    returns: t.int(),
    run(self, { percent }) {
      self.charge_limit_percent = Math.max(50, Math.min(percent, 100));
      return self.charge_limit_percent;
    },
  });

async function methods() {
  const mirror = await Battery.mirror("robot1/battery");
  const percent: number = mirror.percent;
  const left: number = mirror.minutes_left({ draw_a: 12.0 });
  const empty: boolean = mirror.nearly_empty;
  const limit: number = await mirror.set_charge_limit({ percent: 80 });
  const off = mirror.synq.on("smoothed_current_a", updateGauge);
  const battery = await Battery.own("./battery", { charge_mah: 2500 });
  battery.synq.on("charge_limit_percent", (p) => charger.setLimit(p));
  // @ts-expect-error: a property is read-only
  mirror.percent = 3;
  // @ts-expect-error: `percent` is required
  await mirror.set_charge_limit({});
  // @ts-expect-error: no such field to watch
  Battery.onOwner("x", "nope", () => {});
  return [percent, left, empty, limit, off];
}

// --- WASM ---------------------------------------------------------------------------------

export const WasmBattery = synq
  .type("Battery", { id: "8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1" })
  .fields({
    charge_mah: t.float(),
    capacity_mah: t.float().default(5000),
    charge_limit_percent: t.int().default(100),
    history: t.list(t.float()).skipSync(),
  })
  .property("percent", t.float(), wasm.js((self) => (100 * self.charge_mah) / self.capacity_mah))
  .property("lua_percent", t.float(), wasm.lua(`function lua_percent(self) end`))
  .method(
    "minutes_left",
    { params: { draw_a: t.float() }, returns: t.float() },
    wasm.lua(`function minutes_left(self, draw_a) end`),
  )
  .method(
    "js_minutes_left",
    { params: { draw_a: t.float() }, returns: t.float() },
    wasm.js((self, { draw_a }) => (self.charge_mah / 1000 / draw_a) * 60),
  )
  .remote(
    "set_charge_limit",
    { params: { percent: t.int() }, returns: t.int() },
    wasm.js((self, { percent }) => {
      self.charge_limit_percent = Math.max(50, Math.min(percent, 100));
      return self.charge_limit_percent;
    }),
  )
  .remote("voltage_history", {
    params: { minutes: t.int() },
    returns: t.list(t.float()),
    run(self, { minutes }) {
      return self.history.slice(-minutes * 60);
    },
    afterCall: wasm.js(function* (self, replies) {
      for (const reply of replies) {
        yield (reply.decode() as number[]).map((v) => Math.round(v * 100) / 100);
      }
    }),
  });

async function wasmCode() {
  const mirror = await WasmBattery.mirror("robot1/battery");
  const p: number = mirror.percent;
  const m: number = mirror.js_minutes_left({ draw_a: 2 });
  const limit: number = await mirror.set_charge_limit({ percent: 70 });
  const h: number[] = await mirror.voltage_history({ minutes: 1 });
  // The guide's form, the code inside the spec: its arguments can't be inferred.
  WasmBattery.remote("in_spec", {
    params: { percent: t.int() },
    returns: t.int(),
    // @ts-expect-error: `{ percent }` is `never` here
    run: wasm.js((self, { percent }) => percent),
  });
  // @ts-expect-error: wasm.js code is checked against the property's type
  WasmBattery.property("bad", t.float(), wasm.js((self) => self.charge_mah > 1));
  // @ts-expect-error: no such field on self, inside wasm.js
  WasmBattery.property("bad2", t.float(), wasm.js((self) => self.voltage));
  return [p, m, limit];
}

// --- remote methods -----------------------------------------------------------------------

const CHUNK = 1024 * 1024;
export const FileTree = synq
  .type("FileTree", { id: "f4b2d8e6-1a3c-4e5f-9b7d-2c8a0e6f4d13:1" })
  .fields({ root: t.str().default(".").ignoreIncoming() })
  .remote("read", {
    key: "read/data/{path:**}",
    params: { path: t.str(), start: t.int().default(0) },
    stream: t.bytes(),
    async *run(self, { path, start }) {
      const file = await openFile(self.root, path);
      for (let at = start; at < file.size; at += CHUNK) {
        yield new Uint8Array(await file.slice(at, at + CHUNK).arrayBuffer());
      }
    },
  })
  .remote("list", {
    key: "read/list/{path:**}",
    params: { path: t.str() },
    returns: t.list(t.str()),
    run(self, { path }) {
      return listDir(self.root, path);
    },
  })
  .remote("count_down", {
    params: { start: t.int().default(10) },
    stream: t.int(),
    *run(self, { start }) {
      for (let i = start; i >= 0; i--) yield i;
    },
  })
  .remote("calibrate", {
    returns: t.float(),
    timeout: 30_000,
    async run(self) {
      return self.root.length;
    },
  })
  .remote("move", {
    params: { x: t.float(), y: t.float() },
    returns: t.bool(),
    run(self, { x, y }, query) {
      return query === null || query.parameters.get("token") === String(x + y);
    },
  })
  .remote("voltage_history", {
    params: { minutes: t.int() },
    returns: t.list(t.float()),
    run(self, { minutes }) {
      return [minutes];
    },
    async beforeCall(self, call, { minutes }) {
      if (minutes < 1 || minutes > 60) throw new RangeError("minutes must be between 1 and 60");
      await call.sendArgs({ minutes });
    },
    async *afterCall(self, replies) {
      for await (const reply of replies) {
        yield (reply.decode() as number[]).map((v) => Math.round(v * 100) / 100);
      }
    },
  });

export const Snapshot = synq
  .struct("Snapshot", { id: "2b4d6f8a-1c3e-4a5b-8d7f-9e1a3c5b7d46:1" })
  .fields({ taken_at: t.float(), jpeg: t.bytes() })
  .frozen();

export const SnapCamera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .remoteRaw("snapshot", {
    params: { quality: t.int().default(90) },
    returns: Snapshot,
    async *run(self, query, { quality }) {
      const frame = await device.capture(quality);
      for await (const chunk of frame.chunks(64 * 1024)) {
        yield new Reply(chunk, { encoding: "image/jpeg" });
      }
    },
    async *afterCall(self, replies) {
      const parts: BlobPart[] = [];
      for await (const reply of replies) parts.push(reply.payload);
      yield { taken_at: 0, jpeg: new Uint8Array(await new Blob(parts).arrayBuffer()) };
    },
  });

async function remoteMethods() {
  const files = await FileTree.mirror("robot1/files");
  const names: string[] = await files.list({ path: "logs" });
  for await (const chunk of files.read({ path: "logs/today.txt" })) {
    const bytes: Uint8Array = chunk;
  }
  for await (const value of files.count_down({ start: 3 })) {
    const n: number = value;
  }
  const c: number = await files.calibrate();
  const h: number[] = await files.voltage_history({ minutes: 5 });
  const camera = await SnapCamera.mirror("robot1/camera");
  const snap = await camera.snapshot({ quality: 75 });
  const jpeg: Uint8Array = snap.jpeg;
  // @ts-expect-error: a stream is iterated, not awaited for a number
  const wrong: number = await files.count_down();
  return [names, c, h, jpeg];
}

// --- nested objects and links -------------------------------------------------------------

export const Camera = synq
  .type("Camera", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e13:1" })
  .fields({ exposure: t.float().default(0.01) });
export const Gps = synq
  .struct("Gps", { id: "9d2e4c1a-6b3f-4e8d-a5c7-1f0b2d4e6a83:1" })
  .fields({ latitude: t.float(), longitude: t.float() });
export const Robot = synq
  .type("Robot", { id: "c4a7e2f1-8b3d-4c6e-9a1f-5d2b7e0c4a96:1" })
  .fields({ camera: t.link(Camera).optional(), gps: Gps });
export const Fleet = synq
  .type("Fleet", { id: "7b9d1f3a-5c2e-4a8b-9d6f-1e3a5c7b9d24:1" })
  .fields({ robots: t.map(t.link(Robot)) });

async function links() {
  const robot = await Robot.own("./robot");
  robot.gps.latitude = 45.0;
  robot.camera = await Camera.own("./robot/camera");
  robot.camera = await Camera.mirror("otherhost/camera");
  robot.camera = new Link("otherhost/camera");
  const mirror = await Robot.mirror("myhost/robot");
  // @ts-expect-error: the guide's `robot.camera?.exposure`: the field may hold a Link
  console.log(mirror.camera?.exposure);
  const exposure = mirror.camera instanceof Link ? undefined : mirror.camera?.exposure;
  if (mirror.camera instanceof ObjectNotFound) await mirror.camera.rebind();
  const unfollowed = await Robot.mirror("myhost/robot", { followLinks: false });
  const camera = unfollowed.camera instanceof Link ? await unfollowed.camera.resolve(Camera) : undefined;
  return [exposure, camera];
}

// --- fields and their settings ------------------------------------------------------------

export const Jpeg = synq
  .struct("Jpeg", { id: "5e8b1d3f-2a7c-4f9e-8b6d-0c3a5e7f9b12:1" })
  .fields({
    quality: t.int().default(80),
    data: t.bytes().onDemand().qos(qos.background),
  })
  .hooks("data", {
    beforeSend(self, data, sample) {
      sample.send(data, { encoding: "image/jpeg" });
    },
    afterReceive(self, sample) {
      return sample.payload;
    },
  });
export const Settings = synq
  .type("Settings", { id: "a1f3c5e7-9b2d-4f6a-8c0e-2d4f6a8c0e14:1" })
  .fields({
    exposure: t.float().default(0.01).qos(qos.realtime),
    image: t.bytes().ignoreIncoming().lazy(),
    recording: t.bool().reliability(qos.reliable),
    local_cache: t.map(t.str()).skipSync(),
    raw: t.bytes().skipRehydrate(),
    jpeg: Jpeg,
  });

// --- types from schemas -------------------------------------------------------------------

const BatterySchema = {
  $schema: "https://json-schema.org/draft/2020-12/schema",
  "x-spirisynq-schema": 3,
  $id: "urn:uuid:8a5c3e1f-7d9b-4f2a-b6e4-0c1d3f5a7b98:1",
  title: "Battery",
  type: "object",
  properties: {
    voltage: { type: "number", default: 0 },
    cells: { type: "object", additionalProperties: { type: "number" } },
    image: { type: "string", contentEncoding: "base64", "x-yaml-tag": "!!binary" },
    gps: { anyOf: [{ $ref: "#/$defs/Gps" }, { type: "null" }] },
    mode: { type: "string", enum: ["drive", "park"] },
    camera: { type: ["string", "null"], "x-yaml-tag": "!Link", "x-link": "urn:uuid:a1:1" },
    "@frame": { type: "string", contentEncoding: "base64", "x-yaml-tag": "!!binary" },
  },
  $defs: {
    Gps: { type: "object", "x-sync": "fields", properties: { latitude: { type: "number" } } },
  },
  "x-remote-methods": {
    set_limit: {
      parameters: {
        type: "object",
        properties: { percent: { type: "integer" }, hard: { type: "boolean", default: false } },
        required: ["percent"],
        additionalProperties: false,
      },
      returns: { type: "integer" },
    },
    count_down: {
      parameters: { type: "object", properties: {}, required: [], additionalProperties: false },
      returns: { type: "integer" },
      "x-generator": true,
    },
  },
} as const;
export const FromSchema = synq.fromSchema(BatterySchema);

async function fromSchema() {
  const mirror = await FromSchema.mirror("robot1/battery");
  const v: number = mirror.voltage;
  const cells: Record<string, number> = mirror.cells;
  const image: Uint8Array = mirror.image;
  const lat: number | undefined = mirror.gps?.latitude;
  const mode: "drive" | "park" = mirror.mode;
  const frame: Uint8Array = mirror.frame;
  const n: number = await mirror.set_limit({ percent: 80 });
  await mirror.set_limit({ percent: 80, hard: true });
  for await (const i of mirror.count_down({})) {
    const k: number = i;
  }
  // @ts-expect-error: `percent` is required, as the schema says
  await mirror.set_limit({});
  // @ts-expect-error: the schema says voltage is a number
  mirror.voltage = "12";
  // @ts-expect-error: no such field in the schema
  mirror.nothing;
  return [v, cells, image, lat, mode, frame, n];
}

export const used = [gettingStarted, methods, wasmCode, remoteMethods, links, fromSchema];
