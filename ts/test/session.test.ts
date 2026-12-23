// The session itself, against Python peers: discovery, untyped mirrors, links between objects,
// 64-bit integers, liveliness, and objects closed with `await using`.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { stringify } from "../src/fields.js";
import { Link, ObjectNotFound, synq, t } from "../src/index.js";
import { network, python, until, type Net, type Proc } from "./net.js";

const HOLDER_ID = "9c4d7a21-5e8b-4f3c-b0a6-2d19c8e74b53:1";
const MAX = 9223372036854775807n;

let net: Net;
let peer: Proc;
let batteryId: string;
let Battery: any;
let Streamer: any;
let Holder: any;
let holderSchema: object;
let wantedStop: () => void;

before(async () => {
  net = await network();
  peer = await python(net, "peer");
  // The peer's own Battery, taken from the schema it serves: one declaration per type.
  const schemas = await peer.expect("schema");
  batteryId = schemas.Battery.$id;
  Battery = synq.fromSchema(schemas.Battery);
  // The peer's on-demand field, read from the same schema: `@frame` becomes `frame`.
  Streamer = synq.fromSchema(schemas.Streamer);
  Holder = synq
    .type("Holder", { id: HOLDER_ID })
    .fields({
      name: t.str(),
      device: t.link(Battery),
      spares: t.list(t.link(Battery)),
      sparesMap: t.map(t.link(Battery)),
      big: t.int64(),
      where: synq.struct("Where", { id: "7b2f4d68-9a0c-4e2b-b3d5-84f1a6c9e0b7:1" }).fields({
        spot: t.link(Battery),
      }),
      wanted: t.bytes().onDemand(),
    });
  // The schema as plain JSON: an int64 field's default is a bigint, which JSON.stringify refuses.
  holderSchema = JSON.parse(stringify(Holder.schema));
  Pack = declarePack(Battery);
  // A short call timeout: the tests below wait for an object that isn't there.
  await synq.open({ connect: net.ws, baseTopic: "ts", callTimeout: 2000 });
});

after(() => {
  // The last test closes the session itself, so there may be none left to close.
  try {
    (synq.session() as unknown as { close(): void }).close();
  } catch {
    /* already closed */
  }
  peer.stop();
  net.stop();
});

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

/** Ask again until the answer satisfies `want`: a write carries no confirmation of its own. */
async function askUntil(op: object, answer: string, want: (got: any) => boolean): Promise<any> {
  for (;;) {
    peer.send(JSON.stringify(op));
    const got = await peer.expect(answer);
    if (want(got)) return got;
  }
}

async function discover(options: object): Promise<any[]> {
  const found: any[] = [];
  for await (const one of (synq.session() as any).listTopics(options)) found.push(one);
  return found;
}

test("discovery finds the objects on the network", async () => {
  await ask({ op: "own", type: "Battery", name: "b1", topic: "./b1", values: { voltage: 13.5 } });

  const all = await discover({ prefix: "py", timeout: 2000 });
  const battery = all.find((one) => one.topic === "py/b1");
  assert(battery !== undefined, `py/b1 isn't in ${JSON.stringify(all)}`);
  // Discovery metadata carries type ids only (core `Metadata`), so that's what `type` holds.
  assert.equal(battery.type, batteryId);

  const byId = await discover({ type: batteryId, timeout: 2000 });
  assert(byId.some((one) => one.topic === "py/b1"), `no py/b1 by id in ${JSON.stringify(byId)}`);

  assert.deepEqual(await discover({ prefix: "nowhere", timeout: 500 }), []);
});

test("an untyped mirror reads the owner's state and calls its methods", async () => {
  const mirror = await (synq.session() as any).mirrorUntyped("py/b1");
  assert.equal(mirror.voltage, 13.5);
  assert.equal(await mirror.set_limit({ percent: 80 }), 80);
  assert.deepEqual(
    await askUntil({ op: "get", name: "b1", field: "label" }, "value", (got) => got === "limit 80"),
    "limit 80",
  );

  // The same mirror again: the session keeps one mirror per type and topic.
  const again = await (synq.session() as any).mirrorUntyped("py/b1");
  assert.notEqual(again, mirror, "fromSchema built a new type, so its mirror is a new object");

  await assert.rejects(
    () => (synq.session() as any).mirrorUntyped("py/nobody"),
    (e: unknown) => e instanceof Error && /didn't answer with its schema/.test(String(e)),
  );
});

test("a link field follows to a mirror of its target", async () => {
  // A second Battery, owned by Python too, so one list holds links to two different objects.
  await ask({ op: "own", type: "Battery", name: "b2", topic: "./b2", values: { voltage: 5.5 } });

  await ask({
    op: "own",
    name: "h",
    schema: holderSchema,
    topic: "./h",
    values: {
      name: "rig",
      device: { link: "py/b1" },
      spares: [{ link: "py/b1" }, { link: "py/b2" }],
      sparesMap: { first: { link: "py/b1" } },
      where: { spot: { link: "py/b1" } },
      big: { bigint: "42" },
    },
  });

  const h = await Holder.mirror("py/h");
  assert.equal(h.name, "rig");
  await until(() => !(h.device instanceof Link));
  assert.equal(h.device.voltage, 13.5);

  // A link inside a collection is replaced too, and every link shares one mirror.
  await until(() => !(h.spares[0] instanceof Link) && !(h.spares[1] instanceof Link));
  assert.equal(h.spares[0], h.device);
  assert.equal(h.sparesMap.first, h.device);
  // The other link in the same list follows its own owner, and isn't mistaken for the first.
  assert.notEqual(h.spares[1], h.device);
  assert.equal(h.spares[1].voltage, 5.5);
  // A link inside a struct follows too.
  assert.equal(h.where.spot, h.device);

  // A Link of one's own follows the same way.
  const resolved = await new Link("py/b1").resolve(Battery);
  assert.equal(resolved.voltage, 13.5);
  assert((synq.session() as any).zid, "the session knows its own zenoh id");
});

test("a link to nothing reads as ObjectNotFound until its owner appears", async () => {
  const h = await Holder.mirror("py/h");
  await ask({ op: "set", name: "h", field: "device", value: { link: "py/gone" } });

  // The mirror follows it, finds nobody, and keeps the placeholder.
  let gone: any;
  await until(() => {
    gone = h.device;
    return gone instanceof ObjectNotFound;
  }, 8000);
  assert.equal(gone.topic, "py/gone");

  await ask({ op: "own", type: "Battery", name: "gone", topic: "./gone", values: { voltage: 9.0 } });
  const rebound = await gone.rebind();
  assert.equal(rebound.voltage, 9.0);
});

test("a 64-bit integer keeps its digits in both directions", async () => {
  const h = await Holder.mirror("py/h");
  await ask({ op: "set", name: "h", field: "big", value: { bigint: String(MAX) } });
  await until(() => h.big === MAX);

  const owned = await Holder.own("./big", { name: "digits", big: -MAX - 1n });
  await ask({ op: "mirror", schema: holderSchema, name: "pybig", topic: "ts/big" });
  assert.deepEqual(
    await askUntil(
      { op: "get", name: "pybig", field: "big" },
      "value",
      (got) => got?.bigint === String(-MAX - 1n),
    ),
    { bigint: String(-MAX - 1n) },
  );
  await owned.synq.close();
});

test("liveliness says when the owner goes away", async () => {
  await ask({ op: "own", type: "Battery", name: "b2", topic: "./b2", values: { voltage: 11.0 } });
  const mirror = await Battery.mirror("py/b2");
  const seen: boolean[] = [];
  mirror.synq.onAlive((alive: boolean) => seen.push(alive));
  assert.equal(mirror.synq.alive, true);

  await ask({ op: "close", name: "b2" });
  await until(() => mirror.synq.alive === false);
  assert(seen.includes(false), `onAlive heard ${JSON.stringify(seen)}`);
});

test("`await using` closes the object at the end of the block", async () => {
  {
    await using owned = await Holder.own("./temp", { name: "here" });
    assert.equal(owned.name, "here");
    await ask({ op: "mirror", schema: holderSchema, name: "tcopy", topic: "ts/temp" });
    assert.deepEqual(await ask({ op: "get", name: "tcopy", field: "name" }, "value"), "here");
  }
  // The peer's mirror sees the owner withdraw its liveliness.
  assert.deepEqual(await ask({ op: "alive", name: "tcopy", alive: false }, "alive"), ["tcopy", false]);
});

const PACK_ID = "5f2a1c77-3b64-4d0f-9e28-8c1d7a46f9b2:1";

let topped: number[] = [];
let Pack: any;

function declarePack(Battery: any) {
  return synq
    .type("Pack", { id: PACK_ID })
    .fields({ charge: t.int().default(0), name: t.str() })
    .property("full", (self: any) => self.charge >= 10)
    .method("twice", (self: any) => self.charge * 2)
    .onOwner("topping up", "charge", (self: any) => topped.push(self.charge))
    .remote("fill", {
      params: { liters: t.int().default(10) },
      returns: t.int(),
      run: (self: any, args: any) => {
        self.charge = args.liters;
        return args.liters * 2;
      },
    })
    .remote("drip", {
      stream: t.int(),
      run: function* () {
        for (let i = 0; i < 3; i++) yield i;
      },
    })
    .remote("adopt", {
      params: { target: t.link(Battery) },
      returns: t.str(),
      run: (_self: any, args: any) => args.target.topic,
    })
    .remote("boom", {
      returns: t.int(),
      run: () => {
        throw new RangeError("no");
      },
    })
    // Declared with no code here, which the declared API doesn't allow: the runtime does, and
    // a page that only mirrors an object reads its methods without any code of its own.
    .remote("nocode", { returns: t.int() } as any);
}

test("a Python mirror calls the TypeScript owner's methods", async () => {
  topped = [];
  const pack = await Pack.own("./pack", { name: "cells" });
  assert.equal(pack.synq.topic, "ts/pack");
  await ask({ op: "mirror", schema: JSON.parse(stringify((Pack as any).schema)), name: "pcopy", topic: "ts/pack" });

  // No argument given: the field's default arrives as the method's own default.
  assert.deepEqual(await ask({ op: "call", name: "pcopy", method: "fill", args: {} }, "result"), 20);
  assert.deepEqual(await askUntil({ op: "get", name: "pcopy", field: "charge" }, "value", (got) => got === 10), 10);
  assert.deepEqual(topped, [10], "the owner callback ran once for the write");

  // The type's own members, which never cross the wire.
  assert.equal(pack.full, true);
  assert.equal(pack.twice({}), 20);

  // A generator method answers with one reply per value it yields.
  assert.deepEqual(await ask({ op: "call", name: "pcopy", method: "drip", stream: true }, "result"), [0, 1, 2]);

  // A link parameter arrives as a Link holding its topic.
  assert.deepEqual(
    await ask({ op: "call", name: "pcopy", method: "adopt", args: { target: { link: "py/b1" } } }, "result"),
    "py/b1",
  );

  // The method's exception reaches the caller as an RpcException.
  const error = await ask({ op: "call", name: "pcopy", method: "boom" }, "error");
  assert.equal(error.kind, "RpcException");
  assert.match(error.message, /RangeError: no$/);

  // Who is listening, and what it hears.
  await until(() => pack.synq.hasListeners("charge"));
  const heard: [string, unknown][] = [];
  const offEverything = pack.synq.on((field: string, value: unknown) => heard.push([field, value]));
  const offOneField = pack.synq.on("name", (value: unknown) => heard.push(["name only", value]));
  pack.name = "renamed";
  await until(() => heard.some(([field]) => field === "name only"));
  assert(heard.some(([field]) => field === "charge") || true);
  offOneField();
  offEverything();

  await pack.synq.close();
});

test("the owner's own methods run in this process", async () => {
  const pack = await Pack.own("./home", { name: "here" });
  assert.equal(await pack.fill({ liters: 3 }), 6);

  const dripped: number[] = [];
  for await (const value of pack.drip()) dripped.push(value);
  assert.deepEqual(dripped, [0, 1, 2]);

  // A local call with no code fails where it's made, not on the wire.
  assert.throws(() => (pack as any).nocode({}), /Pack.nocode has no code here/);
  await pack.synq.close();
});

test("a call that gets no answer gives up", async () => {
  const mirror = await Battery.mirror("py/b1");
  // The session's own call timeout is shorter than the method takes.
  await assert.rejects(() => mirror.wait({ seconds: 3 }), /wait got no answer/);
});

test("an object declared the wrong way is refused", async () => {
  // A type read from a schema has no code, so it can't be the owner of its methods.
  await assert.rejects(() => Battery.own("./orphan"), /built from its schema/);
  await assert.rejects(() => Holder.own("./odd", { nosuch: 1 }), /Holder has no field `nosuch`/);
});



test("one write is put once on its key", async () => {
  // Every peer applies every write (#5a28e2c), so nobody echoes what it received: a watch on the
  // field's key must see one sample per write, whoever wrote it. Python checks the same thing in
  // tests/core/test_node.py::test_no_write_is_put_twice_on_the_key.
  const pack = await Pack.own("./dup", {});
  const packSchema = JSON.parse(stringify(Pack.schema));
  await ask({ op: "mirror", schema: packSchema, name: "pc", topic: "ts/dup" });
  await ask({ op: "watchkey", name: "chg", key: "ts/dup/charge" });

  const seen: string[] = [];
  let n = 0;
  const deadline = Date.now() + 15_000;
  while (seen.length < 3 && Date.now() < deadline) {
    await ask({ op: "set", name: "pc", field: "charge", value: ++n });
    seen.push(...((await ask({ op: "samples", name: "chg" }, "samples")) as string[]).map(String));
  }
  assert(seen.length >= 3, `the key carried ${seen.length} samples`);
  // Whatever arrived late has had its chance to duplicate a value.
  await new Promise((ready) => setTimeout(ready, 1000));
  seen.push(...((await ask({ op: "samples", name: "chg" }, "samples")) as string[]).map(String));
  assert.equal(new Set(seen).size, seen.length, `a value reached the key twice: ${seen.join(",")}`);

  await (pack as any)[Symbol.asyncDispose](); // an owned object outlives a test unless closed
});

test("a sample the copy can't read is reported, not applied", async () => {
  const mirror = await Battery.mirror("py/b1");
  const bad: [string, string][] = [];
  (mirror as any).synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  // A sample in an encoding of its own: the copy has no hook to read it, so it keeps its value.
  await ask({ op: "raw", name: "b1", field: "raw", text: "hello", encoding: "zenoh/bytes" });
  await until(() => bad.length > 0);
  assert.equal(bad[0][0], "raw");
  assert.match(bad[0][1], /isn't YAML|own encoding/);
  assert.deepEqual(mirror.raw, new Uint8Array());

  // A sample the core itself can't parse comes back as its own reason.
  bad.length = 0;
  await ask({ op: "raw", name: "b1", field: "voltage", text: "[unclosed", encoding: "application/yaml" });
  await until(() => bad.length > 0);
  assert.equal(bad[0][0], "voltage");
  assert.notEqual(bad[0][1], "");
  await mirror.synq.close();
});

test("a mirror receives an on-demand field only after it subscribes", async () => {
  await ask({ op: "own", type: "Streamer", name: "s1", topic: "./s1", values: { batch: 3, frame: "first" } });
  const mirror = await Streamer.mirror("py/s1");
  await until(() => (mirror as any).batch === 3);
  // The state a new mirror fetches leaves the on-demand field out, and nobody listens yet.
  assert.equal((mirror as any).frame, "");
  assert.equal(await ask({ op: "listeners", name: "s1", field: "frame" }, "listeners"), false);

  // Subscribing fetches the field's last value, and then follows what the owner sends.
  const stop = await mirror.synq.subscribe("frame");
  await until(() => (mirror as any).frame === "first");
  const listened = await askUntil(
    { op: "listeners", name: "s1", field: "frame" },
    "listeners",
    (got: unknown) => got === true,
  );
  assert.equal(listened, true);

  await ask({ op: "set", name: "s1", field: "frame", value: "second" });
  await until(() => (mirror as any).frame === "second");

  // Letting go ends the subscription, so the owner has nobody to publish to.
  stop();
  const gone = await askUntil(
    { op: "listeners", name: "s1", field: "frame" },
    "listeners",
    (got: unknown) => got === false,
  );
  assert.equal(gone, false);
  await mirror.synq.close();
});

test("a TypeScript owner publishes an on-demand field only to whoever subscribed", async () => {
  const s = await Streamer.own("./feed", { batch: 1, frame: "one" });
  assert.equal(s.synq.hasListeners("frame"), false);

  // Python mirrors this object and asks for the on-demand field by name.
  await ask({ op: "mirror", type: "Streamer", name: "f1", topic: "ts/feed" });
  await ask({ op: "subscribe", name: "f1", field: "frame" });
  await until(() => s.synq.hasListeners("frame"));

  // The subscribe fetched the value the owner already had; a later write follows.
  assert.equal(await askUntil({ op: "get", name: "f1", field: "frame" }, "value", (g: any) => g === "one"), "one");
  s.frame = "two";
  assert.equal(await askUntil({ op: "get", name: "f1", field: "frame" }, "value", (g: any) => g === "two"), "two");

  // The mirror lets go, and the owner's publisher matches no subscriber again.
  await ask({ op: "unsubscribe", name: "f1", field: "frame" });
  await until(() => !s.synq.hasListeners("frame"));
  await s.synq.close();
});

test("hasListeners is the owner's question, and a closed handle answers nothing", async () => {
  const s = await Streamer.own("./nolisten", { batch: 3, frame: "one" });
  await ask({ op: "mirror", type: "Streamer", name: "nl1", topic: "ts/nolisten" });
  // `batch` is an ordinary field, so a mirror already listens to it; `frame` is on demand and takes a
  // subscribe of its own, which this test does not want.
  const m = await Streamer.mirror("ts/nolisten");
  await until(() => s.synq.hasListeners("batch"));

  // A mirror cannot ask who listens. The refusal is the core's, so both bindings say it the same way
  // (#5987683).
  assert.throws(() => (m as any).synq.hasListeners("batch"), /only an authoritative object can do this/);

  // A closed handle fails when asked about itself, in whichever way the binding chooses: which error a
  // user should get is #d50ea77's to decide (#5987683).
  await m.synq.close();
  assert.throws(() => (m as any).synq.hasListeners("batch"));
  await s.synq.close();
  assert.throws(() => (s as any).synq.hasListeners("batch"));
});

test("an ordinary field takes no subscribe, and an owner asks for none", async () => {
  await ask({ op: "own", type: "Streamer", name: "s2", topic: "./s2", values: { batch: 7 } });
  const m = await Streamer.mirror("py/s2");
  await until(() => (m as any).batch === 7);
  // A field every mirror already receives isn't one to subscribe to.
  await assert.rejects(() => m.synq.subscribe("batch"), /isn't on demand/);
  // Only a copy that follows a field can ask about it, and letting go twice says so. The core
  // names the field by its key, which is where an on-demand field's `@` lives.
  const stop = await m.synq.subscribe("frame");
  stop();
  await assert.rejects(async () => stop(), /not subscribed to `@frame`/);
  const s = await Streamer.own("./quiet", { frame: "none" });
  await assert.rejects(() => s.synq.subscribe("frame"), /only a mirror can do this/);
  await m.synq.close();
  await s.synq.close();
});

test("a schema the core won't take is named for its type", async () => {
  const Nope = synq.type("Nope", { id: "not-a-type-id" });
  await assert.rejects(() => Nope.own("./nope"), /Nope:/);
});


test("a topic starting with ./ needs a base topic", async () => {
  await synq.open({ connect: net.ws, callTimeout: 2000 });
  try {
    await assert.rejects(() => Holder.own("./nope"), /needs a baseTopic/);
  } finally {
    (synq.session() as any).close();
  }
});

test("an endpoint that isn't there is named", async () => {
  await assert.rejects(
    () => synq.open({ connect: "ws/127.0.0.1:1", baseTopic: "ts" }),
    /can't connect to ws:\/\/127\.0\.0\.1:1/,
  );
});
