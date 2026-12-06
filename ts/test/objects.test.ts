// Objects in the browser binding against Python peers: mirroring, owning, fields of each kind,
// callbacks and signals.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { qos, synq, t } from "../src/index.js";
import { network, python, until, type Net, type Proc } from "./net.js";

const Gps = synq.struct("Gps", { id: "6a1e3c5b-7d9f-4b2a-8c4e-1f3a5c7e9b20:1" }).fields({
  latitude: t.float(),
  longitude: t.float(),
});

/** The peer's Battery, declared again here: the same schema, so either can own it. */
const Battery = synq
  .type("Battery", { id: "3f1c9a2e-5b7d-4e8f-a1c3-6d9b2e4f7a10:1" })
  .fields({
    voltage: t.float().default(12.5),
    cells: t.list(t.float()),
    label: t.str(),
    raw: t.bytes(),
    tags: t.set(t.str()),
    counts: t.map(t.int()),
    gps: Gps,
  })
  .remote("set_limit", {
    params: { percent: t.int() },
    returns: t.int(),
    run(self, { percent }) {
      self.label = `limit ${percent}`;
      return percent;
    },
  })
  .remote("count_down", {
    params: { start: t.int().default(3) },
    stream: t.int(),
    *run(_self, { start }) {
      for (let i = start; i >= 0; i--) yield i;
    },
  })
  .remote("fail", {
    run() {
      throw new RangeError("no");
    },
  })
  .remote("wait", {
    params: { seconds: t.float().default(1) },
    run() {
      /* this copy answers at once; the Python one sleeps */
    },
  });

let net: Net;
let peer: Proc;
let schemas: Record<string, any>;

before(async () => {
  net = await network();
  peer = await python(net, "peer");
  schemas = await peer.expect("schema");
  await synq.open({ connect: net.ws, baseTopic: "ts" });
});

after(() => {
  (synq.session() as unknown as { close(): void }).close();
  peer.stop();
  net.stop();
});

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

/** Ask again until the answer satisfies `want`: a write carries no confirmation of its own. */
async function askUntil(op: object, answer: string, want: (got: any) => boolean): Promise<any> {
  for (let i = 0; i < 50; i++) {
    const got = await ask(op, answer);
    if (want(got)) return got;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`${JSON.stringify(op)} never answered with what was wanted`);
}

test("a type declared in TypeScript has the schema its Python declaration has", () => {
  assert.deepEqual(synq.schemaOf(Battery), schemas.Battery);
});

test("a mirror of a Python owner", async () => {
  await ask({
    op: "own",
    type: "Battery",
    name: "b1",
    topic: "b1",
    values: { voltage: 11.5, cells: [3.7, 3.8], raw: { bytes: "AAEC" }, tags: ["a", "b"], counts: { x: 1 } },
  });
  const mirror = await Battery.mirror("py/b1");
  assert.equal(mirror.voltage, 11.5);
  assert.deepEqual(mirror.cells, [3.7, 3.8]);
  assert.deepEqual(mirror.raw, new Uint8Array([0, 1, 2]));
  assert.deepEqual(mirror.tags, new Set(["a", "b"]));
  assert.deepEqual(mirror.counts, { x: 1 });
  assert.equal(mirror.gps.latitude, 0);
  assert.equal(mirror.synq.alive, true);
  const seen: number[] = [];
  mirror.synq.on("voltage", (v: number) => seen.push(v));
  await ask({ op: "set", name: "b1", field: "voltage", value: 13.5 });
  await until(() => mirror.voltage === 13.5);
  await until(() => seen.includes(13.5));
  await ask({ op: "setsub", name: "b1", field: "gps", sub: "latitude", value: 45.5 });
  await until(() => mirror.gps.latitude === 45.5);
  // A mirror's write is an ordinary put: every process that hears it takes it, and the owner
  // answers no confirmation, so the read is asked again until the new value arrives.
  mirror.voltage = 3;
  assert.deepEqual(
    await askUntil({ op: "get", name: "b1", field: "voltage" }, "value", (v) => v === 3),
    3,
  );
  await mirror.synq.close();
});

test("calls from TypeScript to a Python owner", async () => {
  await ask({ op: "own", type: "Battery", name: "b2", topic: "b2" });
  const mirror = await Battery.mirror("py/b2");
  assert.equal(await mirror.set_limit({ percent: 80 }), 80);
  const values: number[] = [];
  for await (const v of mirror.count_down({ start: 2 })) values.push(v);
  assert.deepEqual(values, [2, 1, 0]);
  await assert.rejects(mirror.fail(), { name: "RpcError", kind: "ValueError", message: "no" });
  await mirror.synq.close();
});

test("a TypeScript owner, mirrored and called from Python", async () => {
  const owner = await Battery.own("battery", { voltage: 10.5, tags: new Set(["x"]) });
  assert.equal(owner.synq.topic, "ts/battery");
  await ask({ op: "mirror", type: "Battery", name: "m1", topic: "ts/battery", watch: ["voltage"] });
  assert.deepEqual(await ask({ op: "get", name: "m1", field: "tags" }, "value"), ["x"]);
  owner.voltage = 9.5;
  assert.deepEqual(await peer.expect("changed"), ["m1", "voltage", 9.5]);
  // A struct's field is a key of its own: the write travels alone, and nothing confirms it.
  owner.gps.latitude = 12.25;
  const gps = await askUntil(
    { op: "get", name: "m1", field: "gps" },
    "value",
    (v) => v?.latitude === 12.25,
  );
  assert.equal(gps.longitude, 0);
  assert.equal(await ask({ op: "call", name: "m1", method: "set_limit", args: { percent: 70 } }, "result"), 70);
  assert.equal(owner.label, "limit 70");
  assert.deepEqual(await ask({ op: "call", name: "m1", method: "count_down", args: { start: 1 }, stream: true }, "result"), [1, 0]);
  // The caller re-raises what the owner threw, naming the object it came from: that's how
  // Python's RpcException reads (`[topic] Kind: message`).
  assert.deepEqual(await ask({ op: "call", name: "m1", method: "fail" }, "error"), {
    kind: "RpcException",
    message: "[ts/battery] RangeError: no",
  });
  // A write from Python reaches the owner.
  await ask({ op: "set", name: "m1", field: "voltage", value: 1.5 });
  await until(() => owner.voltage === 1.5);
  await ask({ op: "close", name: "m1" });
  await owner.synq.close();
});

// Whether a mirror's callback runs for values that arrive during rehydrate is pinned below: this case
// checks the owner's hook, and that a mirror's hook runs for a change that arrives after the copy
// follows the field.
test("callbacks on the owner and on mirrors", async () => {
  const Meter = synq
    .type("Meter", { id: "0b2d4f6a-8c1e-4a3b-9d5f-7e9a1b3c5d72:1" })
    .fields({ current_a: t.float(), peak_a: t.float(), smoothed_a: t.float().qos(qos.background) })
    .onOwner("track_peak", "current_a", (self) => {
      if (self.current_a > self.peak_a) self.peak_a = self.current_a;
    })
    .onMirror("smooth", "current_a", (self) => {
      self.smoothed_a = 0.5 * self.smoothed_a + 0.5 * self.current_a;
    });
  const owner = await Meter.own("meter");
  owner.current_a = 31;
  assert.equal(owner.peak_a, 31);
  owner.current_a = 12;
  assert.equal(owner.peak_a, 31);
  const mirror = await Meter.mirror("ts/meter");
  await until(() => mirror.current_a === 12);
  owner.current_a = 20;
  await until(() => mirror.current_a === 20);
  // The change that arrived after the mirror followed the field is what runs the hook: 0.5*0 + 0.5*20.
  // The state this binding fetched when the mirror opened went into the object without a callback: it's
  // the copy's starting point, not a change. Python's binding runs a callback for that state instead,
  // and the handler sees only what the fetch left; its test pins that. Neither drops a later change.
  assert.equal(mirror.smoothed_a, 10);
  assert.equal(owner.smoothed_a, 0); // a mirror callback's writes stay on the mirror
  await mirror.synq.close();
  await owner.synq.close();
});

test("a callback gets the object, and which of its fields changed", async () => {
  const Pair = synq
    .type("Pair", { id: "0b2d4f6a-8c1e-4a3b-9d5f-7e9a1b3c5d73:1" })
    .fields({ a: t.int(), b: t.int(), seen: t.str() })
    .onOwner("note", ["a", "b"], (self, change) => {
      self.seen = `${change.triggerField}:${self.a}/${self.b}`; // the value is read off the object
    })
    .onOwner("double", "a", (self) => {
      self.b = 2 * self.a; // what the next callback then sees
    });
  const pair = await Pair.own("pair");
  pair.a = 3;
  assert.equal(pair.b, 6);
  // `note` ran for a, then again when `double` set b: the second naming b, and seeing both values.
  assert.equal(pair.seen, "b:3/6");
  await pair.synq.close();
});

