// Types with no network at all: a schema Python wrote reads back, the same type declared in
// TypeScript writes the same schema, and what this version hasn't got says so by name.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { qos, synq, t, wasm } from "../src/index.js";

/** What Python wrote for ts/test/peers/flags.py. Regenerate it with the command in that file. */
const fixture = JSON.parse(readFileSync(new URL("./fixtures/Flags.schema.json", import.meta.url), "utf8"));

const Gps = synq
  .struct("Gps", { id: "6a1e3c5b-7d9f-4b2a-8c4e-1f3a5c7e9b20:1" })
  .fields({ latitude: t.float(), longitude: t.float() });

/** ts/test/peers/flags.py declared here instead. Same type id, same fields, same settings. */
const Flags = synq
  .type("Flags", { id: "7c4b9d1e-2f6a-4c38-9b5a-8e0d1f2a3b4c:1" })
  .fields({
    plain: t.float(),
    numbers: t.list(t.int()).optional(),
    place: Gps.optional(),
    raw: t.bytes(),
    tags: t.set(t.str()).optional(),
    counts: t.map(t.int()).optional(),
    optional_str: t.str().optional(),
    slow: t.float().qos(qos.background),
    sure: t.int().reliability({ reliable: true }),
    mine: t.int().ignoreIncoming(),
    stream: t.bytes().onDemand().ignoreIncoming().lazy(),
    big_state: t.int().skipRehydrate(),
  });

/** A field's description, from the builder's own parts. The parts are not public API; a test reads them
 * to see what a schema landed as. */
function described(type: unknown, name: string): any {
  return (type as any).parts.fieldMap[name];
}

test("a type declared in TypeScript writes the schema Python writes for it", () => {
  assert.deepEqual(synq.schemaOf(Flags), fixture);
});

test("a schema reads back with its fields' settings", () => {
  const read = synq.fromSchema(fixture);
  // What it was given is what it serves: the schema travels unchanged.
  assert.deepEqual(synq.schemaOf(read), fixture);

  assert.equal(described(read, "plain").kind, "float");
  assert.equal(described(read, "numbers").kind, "list");
  assert.equal(described(read, "numbers").settings.optional, true);
  assert.equal(described(read, "tags").kind, "set");
  assert.equal(described(read, "counts").kind, "map");
  assert.equal(described(read, "raw").kind, "bytes");
  assert.equal(described(read, "slow").settings.priority, "background");
  assert.equal(described(read, "sure").settings.reliable, true);
  assert.equal(described(read, "mine").settings.ignoreIncoming, true);
  assert.equal(described(read, "stream").settings.onDemand, true);
  assert.equal(described(read, "stream").settings.lazy, true);
  assert.equal(described(read, "big_state").settings.skipRehydrate, true);

  // The struct came from $defs, with its own fields and tag.
  const place = described(read, "place");
  assert.equal(place.settings.optional, true);
  assert.equal(place.item.name, "Gps");
  assert.equal(place.item.isFrozen, false);
  assert.deepEqual(Object.keys(place.item.fieldMap), ["latitude", "longitude"]);
});

test("a schema with no title and no fields still reads as a type", () => {
  const read = synq.fromSchema({ type: "object" });
  assert.equal((read as any).name, "Untyped");
  assert.deepEqual(synq.schemaOf(read), { type: "object" });
});

test("a remote method reads from a schema with its key, generator and return", () => {
  const read = synq.fromSchema({
    $id: "urn:uuid:1b2c3d4e-5f60-7182-93a4-b5c6d7e8f901:1",
    title: "Serving",
    type: "object",
    properties: { name: { type: "string" } },
    "x-remote-methods": {
      grab: { "x-key": "name", parameters: { properties: {}, required: [] }, returns: { type: "null" } },
      feed: { "x-generator": true, parameters: { required: [] }, returns: { type: "string" } },
    },
  });
  const remotes = (read as any).parts.remotes;
  assert.equal(remotes.grab.key, "name");
  assert.equal(remotes.grab.stream, false);
  assert.equal(remotes.feed.stream, true);
  // A parameter nothing requires and nothing defaults is optional.
  assert.equal(remotes.grab.params.name === undefined, true);
});

test("a link reads as a link to the type named for it", () => {
  const target = synq.type("Target", { id: "urn:uuid:2c3d4e5f-6071-8293-a4b5-c6d7e8f90a1b:1" });
  const read = synq.fromSchema(
    {
      $id: "urn:uuid:3d4e5f60-7182-93a4-b5c6-d7e8f90a1b2c:1",
      title: "Holder",
      type: "object",
      properties: {
        one: { type: "string", "x-link": "urn:uuid:2c3d4e5f-6071-8293-a4b5-c6d7e8f90a1b:1" },
        many: { type: "array", items: { type: "string", "x-link": "urn:uuid:missing-never-referenced:1" } },
      },
    },
    { links: { "urn:uuid:2c3d4e5f-6071-8293-a4b5-c6d7e8f90a1b:1": () => target } },
  );
  const one = described(read, "one");
  assert.equal(one.kind, "link");
  assert.equal(one.target(), target);
  // A link whose type nobody gave stays a link with nothing behind it.
  assert.equal(described(read, "many").item.target, null);
});

test("a struct builds: fields added, frozen, or used as an optional field", () => {
  // Read as `any`: fieldMap and isFrozen are the builder's own parts, not in the declared API.
  const built: any = Gps.fields({ height: t.float() }).frozen();
  assert.deepEqual(Object.keys(built.fieldMap), ["latitude", "longitude", "height"]);
  assert.equal(built.isFrozen, true);
  // The original is untouched: each step returns a new struct.
  assert.deepEqual(Object.keys((Gps as any).fieldMap), ["latitude", "longitude"]);
  assert.equal((Gps.optional() as any).kind, "struct");
});

test("a callback needs a field that exists and a function that isn't async", () => {
  // Called through `any`: these are the calls the declared types already refuse, which the code
  // still has to answer when JavaScript calls it anyway.
  const loose = Flags as any;
  assert.throws(() => loose.onOwner("watch", "nothing", () => {}), TypeError);
  assert.throws(
    () => loose.onMirror("watch", "plain", async () => {}),
    /can't be async: it runs in the change's own turn/,
  );
  const both = loose.onOwner("watch", ["plain", "mine"], () => {});
  assert.equal(both.parts.onOwner.length, 1);
  // A callback that isn't a function at all is WASM code, which this version hasn't got.
  assert.throws(() => loose.onMirror("watch", "plain", {}), /isn't in this version/);
});

test("two fields can't share a name", () => {
  assert.throws(() => (Flags as any).fields({ plain: t.int() }), /already has a member/);
  const named = Flags.onMirror("late", "plain", () => {});
  assert.equal((named as any).parts.onMirror.length, 1);
});

test("what this version hasn't got throws by name", () => {
  for (const f of [wasm.js, wasm.lua, wasm.javascript]) {
    assert.throws(() => (f as unknown as () => unknown)(), /WASM code/);
  }
  const loose = Flags as any;
  assert.throws(() => (Gps as any).hooks("latitude", {}), /Field hooks/);
  assert.throws(() => loose.hooks("plain", {}), /beforeSend/);
  assert.throws(() => loose.remoteRaw("x", {}), /remoteRaw/);
  // `code` is WASM code in the guide's API: any value for it goes unanswered.
  assert.throws(() => loose.property("x", t.float(), {}), /WASM code/);
  assert.throws(() => loose.method("x", () => {}, {}), /WASM code/);
  assert.throws(() => loose.remote("x", { run: {} }), /WASM code/);
  assert.throws(() => loose.remote("x", { run() {}, beforeCall() {} }), /beforeCall/);
});

test("a type id is used as it stands when it is already a URN or a URL", () => {
  const idOf = (name: string, id: string) => (synq.schemaOf(synq.type(name, { id })) as any).$id;
  assert.equal(idOf("Plain", "9b8a7c6d-5e4f-3a2b-1c0d-9e8f7a6b5c4d:1"), "urn:uuid:9b8a7c6d-5e4f-3a2b-1c0d-9e8f7a6b5c4d:1");
  assert.equal(idOf("Urn", "urn:uuid:8b7a6c5d-4e3f-2a1b-0c9d-8e7f6a5b4c3d:1"), "urn:uuid:8b7a6c5d-4e3f-2a1b-0c9d-8e7f6a5b4c3d:1");
  assert.equal(idOf("Url", "https://example.org/gadget:v2"), "https://example.org/gadget:v2");
});

test("a description that names several kinds reads as a field with no kind", () => {
  const read = synq.fromSchema({
    $id: "urn:uuid:4e5f6071-8293-a4b5-c6d7-e8f90a1b2c3d:1",
    title: "Mixed",
    type: "object",
    properties: {
      either: { anyOf: [{ type: "string" }, { type: "integer" }, { type: "null" }] },
      both: { type: ["array", "object"] },
      nothing: true,
      deny: false,
    },
  });
  // Several kinds and no one kind: a field of anything, but `either` allows null.
  assert.equal(described(read, "either").kind, "any");
  assert.equal(described(read, "either").settings.optional, true);
  assert.equal(described(read, "both").kind, "any");
  assert.equal(described(read, "both").settings.optional, false);
  // A boolean schema describes nothing: `true` and `false` both read as a field of anything.
  assert.equal(described(read, "nothing").kind, "any");
  assert.equal(described(read, "deny").kind, "any");
});

test("a member can't take the name synq, and an optional parameter defaults to null", () => {
  // Called through `any`: the declared types refuse a member named synq, and a repeated name.
  const loose = Flags as any;
  assert.throws(() => loose.fields({ synq: t.int() }), /can't be a member's/);
  assert.throws(() => loose.remote("plain", { returns: t.int(), run: () => 0 }), /already has a member named `plain`/);

  // A parameter that's optional and has no default says so with a null default, as Python does.
  const maybe = loose.remote("maybe", { params: { at: t.str().optional() }, returns: t.int(), run: () => 0 });
  const written = synq.schemaOf(maybe) as any;
  assert.equal(written["x-remote-methods"].maybe.parameters.properties.at.default, null);
  assert.deepEqual(written["x-remote-methods"].maybe.parameters.required, []);
});

test("a plain boolean property reads as a field of true or false", () => {
  const read = synq.fromSchema({
    $id: "urn:uuid:4e5f6071-8293-a4b5-c6d7e8f90a1b:1",
    title: "Switched",
    type: "object",
    properties: { on: { type: "boolean" }, note: true },
  });
  assert.equal(described(read, "on").kind, "bool");
});

test("a name or a setting this version doesn't know still reads", () => {
  const read = synq.fromSchema({
    $id: "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b9:1",
    title: "Odd",
    type: "object",
    properties: {
      normal: { type: "integer", default: 1 },
      "@video": { type: "string", "x-yaml-tag": "!!binary" },
      wobble: { type: "string", default: "", "x-wobble": 3, "x-whatever": { a: 1 } },
    },
    "x-nope": 7,
  });

  // An on-demand field's `@` belongs to its key, not to the member's name: Python names that
  // field `video` too, since no language can write a member called `@video`.
  assert.equal(described(read, "video").kind, "bytes");
  const written = synq.schemaOf(read) as any;
  assert.deepEqual(Object.keys(written.properties), ["normal", "@video", "wobble"]);

  // What the reader doesn't know travels through unchanged instead of failing or being dropped.
  assert.equal(written["x-nope"], 7);
  assert.deepEqual(written.properties.wobble["x-whatever"], { a: 1 });
});
