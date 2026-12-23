// Modules written by `synq schema generate --lang ts`, used at run time: a page mirrors and owns
// objects whose Python class was built from the same schema, in both directions, with links taken
// from the module the generated file imports. The modules are fixtures: regenerate them as
// `ts/test/peers/inventory.py` says.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { synq } from "spirisynq";

import { stringify } from "../src/fields.js";
import { Crate } from "./fixtures/generated/Crate.js";
import { Depot } from "./fixtures/generated/Depot.js";
import { network, python, until, type Net, type Proc } from "./net.js";

let net: Net;
let peer: Proc;

/** The schema a generated module carries, as plain JSON: what the Python peer reads. */
function jsonOf(type: unknown): object {
  const schema = (type as { schema?: object }).schema;
  assert(schema !== undefined, "the module carries its schema");
  return JSON.parse(stringify(schema as never));
}

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

/** Ask the peer for a field until it reads `want`: a write across the wire has no receipt. */
async function untilValue(name: string, field: string, want: unknown): Promise<void> {
  const deadline = Date.now() + 5000;
  for (;;) {
    const got = await ask({ op: "get", name, field }, "value");
    if (got === want) return;
    if (Date.now() > deadline) throw new Error(`${name}.${field} reads ${JSON.stringify(got)}`);
  }
}

before(async () => {
  net = await network();
  peer = await python(net, "peer");
  // Milliseconds: a test that waits for an object which isn't there shouldn't wait long.
  await synq.open({ connect: net.ws, baseTopic: "ts", callTimeout: 1500 });

  // Python owns these through `class_from_schema`, so its methods have no code either: the same
  // kind of class the generated module builds.
  await ask({
    op: "own",
    type: "Crate",
    name: "pc",
    topic: "crate",
    values: { label: "a", weight: 2.5 },
  });
  await ask({
    op: "own",
    type: "Depot",
    name: "pd",
    topic: "depot",
    values: { name: "east", mode: "drive", free: 7, shelf: { link: "py/crate" } },
  });
});

after(async () => {
  try {
    (synq.session() as unknown as { close(): void }).close();
  } catch {
    /* already closed */
  }
  peer.stop();
  net.stop();
});

test("a generated module mirrors what Python owns from the same schema", async () => {
  const depot = await Depot.mirror("py/depot");
  assert.equal(depot.name, "east");
  assert.equal(depot.mode, "drive");
  assert.equal(depot.free, 7);

  // An `enum` in the schema is a field of anything to TypeScript: the value travels as text.
  await ask({ op: "set", name: "pd", field: "mode", value: "park" });
  await until(() => depot.mode === "park");

  depot.name = "west";
  await untilValue("pd", "name", "west");
});

test("a generated module follows a link with the module it imports", async () => {
  const depot = await Depot.mirror("py/depot");
  const shelf = depot.shelf as any;
  assert(shelf !== null && typeof shelf === "object", `the link stayed a link: ${JSON.stringify(shelf)}`);
  await until(() => shelf.label === "a");
  assert.equal(shelf.weight, 2.5);

  // A field of the target, written by the page, reaches the Python owner of the link's object.
  shelf.weight = 3;
  await untilValue("pc", "weight", 3);
});

test("a generated module calls the methods Python declared", async () => {
  const depot = await Depot.mirror("py/depot");
  assert.equal(await depot.reserve({ count: 2 }), 5);

  // `stock_of` names its own key from a parameter (`x-key`), so the call goes to that key.
  assert.equal(await depot.stock_of({ sku: "bolt" }), 4);

  // A generator method arrives as a stream of values, not one.
  const heard: number[] = [];
  for await (const n of depot.count_down({ start: 3 })) heard.push(n as number);
  assert.deepEqual(heard, [0, 1, 2]);
});

test("a page can't own a type whose methods have no code to answer", async () => {
  await assert.rejects(
    () => Depot.own("./depot", { name: "north" }),
    /Depot was built from its schema, so it has no code to answer its remote methods/,
  );
});

test("a generated module with no methods owns an object Python mirrors", async () => {
  const crate = await Crate.own("./crate", { label: "z", weight: 1 });
  await ask({ op: "mirror", schema: jsonOf(Crate), name: "mc", topic: "ts/crate" });
  await untilValue("mc", "label", "z");
  crate.label = "y";
  await untilValue("mc", "label", "y");

  // `mirrorUntyped` fetches the schema and builds a copy with no module at all.
  const bare = await synq.session().mirrorUntyped("py/depot");
  await until(() => typeof bare.free === "number");
  bare.free = 9;
  await untilValue("pd", "free", 9);
  await (crate as any)[Symbol.asyncDispose]();
});
