// What a page can see without being told: `listTopics` over zenoh's own discovery query, filtered
// by type (including the types a type extends) and by prefix, with mirrors that claim nothing. The
// objects are the inventory types of `ts/test/peers/inventory.py`, whose modules are fixtures.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { synq } from "spirisynq";

import { Crate } from "./fixtures/generated/Crate.js";
import { Depot } from "./fixtures/generated/Depot.js";
import { Rack } from "./fixtures/generated/Rack.js";
import { network, python, until, type Net, type Proc } from "./net.js";

let net: Net;
let peer: Proc;

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

type Found = { topic: string; type: string; owner: string };

/** One discovery round, as the entries it found. */
async function topics(options: { type?: unknown; prefix?: string; timeout?: number } = {}) {
  const found: Found[] = [];
  for await (const e of synq.session().listTopics(options as never)) found.push(e);
  return found;
}

function names(found: { topic: string }[]): string[] {
  return found.map((e) => e.topic).sort();
}

before(async () => {
  net = await network();
  peer = await python(net, "peer");
  // Milliseconds: a test that waits for an object which isn't there shouldn't wait long.
  await synq.open({ connect: net.ws, baseTopic: "ts", callTimeout: 1500 });

  await ask({ op: "own", type: "Crate", name: "pc", topic: "crate", values: { label: "a", weight: 2.5 } });
  await ask({ op: "own", type: "Rack", name: "pr", topic: "rack", values: { name: "east", rows: 3 } });
  // The page owns one too, in its own base topic.
  await Crate.own("./crate", { label: "z", weight: 1 });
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

test("a page finds objects it was never told about", async () => {
  const found = await topics();
  assert.deepEqual(names(found), ["py/crate", "py/rack", "ts/crate"]);
  const byTopic = new Map(found.map((e) => [e.topic, e.type]));
  assert.equal(byTopic.get("py/crate"), Crate.typeId);
  assert.equal(byTopic.get("py/rack"), Rack.typeId);
});

test("a page finds them by type, including the types a type extends", async () => {
  // A Rack is a Depot, so a search for Depot answers with the rack and nothing else.
  assert.deepEqual(names(await topics({ type: Depot })), ["py/rack"]);
  assert.deepEqual(names(await topics({ type: Rack })), ["py/rack"]);
  assert.deepEqual(names(await topics({ type: Crate })), ["py/crate", "ts/crate"]);

  // The same search by the type's id, which is how a schema names it.
  assert.deepEqual(names(await topics({ type: Depot.typeId })), ["py/rack"]);
});

test("a prefix narrows the search to one project's objects", async () => {
  assert.deepEqual(names(await topics({ prefix: "py" })), ["py/crate", "py/rack"]);
  assert.deepEqual(names(await topics({ prefix: "ts" })), ["ts/crate"]);
});

test("a mirror of an object adds no entry of its own", async () => {
  const crate = await Crate.mirror("py/crate");
  assert.equal(crate.label, "a");
  assert.deepEqual(names(await topics()), ["py/crate", "py/rack", "ts/crate"]);

  // A query for the type still answers once per object, not once per copy.
  assert.deepEqual(names(await topics({ type: Crate })), ["py/crate", "ts/crate"]);
});

test("an object that stopped answering drops out", async () => {
  await ask({ op: "close", name: "pc" });
  const deadline = Date.now() + 15_000;
  for (;;) {
    const found = names(await topics());
    if (!found.includes("py/crate")) {
      assert.deepEqual(found, ["py/rack", "ts/crate"]);
      break;
    }
    if (Date.now() > deadline) throw new Error(`py/crate is still there: ${found.join(" ")}`);
  }
});
