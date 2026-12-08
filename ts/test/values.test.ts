// Values crossing the wire with no network: defaults, bytes marked by where they sit, big integers,
// sets, maps, links and structs. These are the binding's own value functions, in src/fields.ts.
import assert from "node:assert/strict";
import { test } from "node:test";

// fields.js holds the runtime `t`: the one index.js re-exports is typed for declarations, and these
// tests call the value functions directly.
import { RpcError, TimeoutError } from "../src/index.js";
import { Field, SchemaBuilder, defaultOf, parse, stringify, t, topicOf, toJson, unwrap, wrap } from "../src/fields.js";

/** A struct with a bytes field and a field that doesn't travel. */
const Place = {
  isStruct: true as const,
  name: "Place",
  isFrozen: false,
  tag: "!Place",
  fieldMap: {
    latitude: t.float(),
    blob: t.bytes(),
    secret: t.int().skipSync(),
  },
};

const value = {
  big: 12345678901234567890n,
  raw: new Uint8Array([0, 255, 16]),
  tags: new Set(["b", "a"]),
  counts: new Map<any, any>([["x", 1]]),
  place: { latitude: 1.5, blob: new Uint8Array([7]), secret: 3 },
};

test("every kind has the default its declaration leaves it with", () => {
  assert.equal(defaultOf(t.int()), 0);
  assert.equal(defaultOf(t.int64()), 0n);
  assert.equal(defaultOf(t.bool()), false);
  assert.equal(defaultOf(t.str()), "");
  assert.deepEqual(defaultOf(t.bytes()), new Uint8Array());
  assert.deepEqual(defaultOf(t.list(t.int())), []);
  assert.deepEqual(defaultOf(t.map(t.int())), {});
  assert.deepEqual(defaultOf(t.set(t.str())), new Set());
  assert.deepEqual(defaultOf(Place), { latitude: 0, blob: new Uint8Array(), secret: 0 });
  assert.equal(defaultOf(t.link({} as any)), undefined);
  assert.equal(defaultOf(t.str().optional()), null);
  assert.equal(defaultOf(t.int().default(7)), 7);

  // A default that can be mutated is copied, so two instances don't share one.
  const tags = t.set(t.str()).default(new Set(["a"]));
  const first = defaultOf(tags) as Set<string>;
  const second = defaultOf(tags) as Set<string>;
  assert.deepEqual(first, new Set(["a"]));
  assert.notEqual(first, second);
  assert.notEqual(defaultOf(t.bytes().default(new Uint8Array([1, 2]))), defaultOf(t.bytes().default(new Uint8Array([1, 2]))));
});

test("an undescribed value writes as JSON, with each byte string marked where it sits", () => {
  const marks = { bytes: [] as (string | number)[][] };
  assert.deepEqual(toJson(value, null, [], marks), {
    big: 12345678901234567890n,
    raw: "AP8Q",
    tags: ["b", "a"],
    counts: { x: 1 },
    place: { latitude: 1.5, blob: "Bw==", secret: 3 },
  });
  assert.deepEqual(marks.bytes, [["raw"], ["place", "blob"]]);
});

test("a struct writes its own fields, skips the ones that don't travel, and defaults the rest", () => {
  const marks = { bytes: [] as (string | number)[][] };
  // The skipped field is left out, and a value that doesn't name a field gets that field's default.
  assert.deepEqual(toJson({ latitude: 1.5 }, Place as any, [], marks), { latitude: 1.5, blob: "" });
  assert.deepEqual(marks.bytes, [["blob"]]);
});

test("the same text reads back as values, marked bytes as byte strings", () => {
  const described = t.map(t.link({ isType: true, name: "Target" } as any));
  assert.deepEqual(toJson({ one: "topic/one" }, described, [], { bytes: [] }), { one: "topic/one" });

  const text = wrap({ big: 42n, raw: new Uint8Array([1, 2, 3]), place: { latitude: 2.5 } }, null);
  const read: any = unwrap(parse(text), null, (topic, target) => ({ topic, target }));
  assert.deepEqual(read, {
    // Nothing describes this value, so a small integer reads back as a number: only an int64 field,
    // or an integer too big for a number exactly, comes back as a bigint.
    big: 42,
    raw: new Uint8Array([1, 2, 3]),
    place: { latitude: 2.5 },
  });

  // A described struct keeps its kinds: a set reads back as a Set, an int64 as a bigint.
  const Shaped = {
    isStruct: true as const,
    name: "Shaped",
    isFrozen: false,
    tag: "!Shaped",
    fieldMap: { big: t.int64(), tags: t.set(t.str()), place: Place },
  };
  const wrapped = wrap(
    { big: 7n, tags: new Set(["a", "b"]), place: { latitude: 1, blob: new Uint8Array([5]) } },
    Shaped,
  );
  const back: any = unwrap(parse(wrapped), Shaped, () => null);
  assert.equal(back.big, 7n);
  assert.deepEqual(back.tags, new Set(["a", "b"]));
  assert.deepEqual(back.place.latitude, 1);
  assert.deepEqual(back.place.blob, new Uint8Array([5]));

  // An integer too big for a number exactly becomes a bigint on the way in; a small one stays a number.
  const big = parse('{"value":12345678901234567890}');
  assert.equal(typeof big.value, "bigint");
  assert.equal(big.value, 12345678901234567890n);
  assert.equal(parse('{"value":42}').value, 42);
});

test("a link writes its topic and reads through the resolver it was given", () => {
  assert.equal(topicOf("a/topic"), "a/topic");
  assert.equal(topicOf(null), null);
  assert.equal(topicOf(undefined), null);
  assert.equal(topicOf({ topic: "an/object" }), "an/object");
  assert.equal(topicOf({ synq: { topic: "a/mirror" } }), "a/mirror");
  assert.throws(() => topicOf(5), /a link holds an object, a Link or a topic/);

  const target = { isType: true, name: "Target" };
  assert.equal(toJson("a/topic", t.link(target as any), [], { bytes: [] }), "a/topic");
  // A plain object the binding holds is its topic too.
  assert.equal(toJson({ synq: { topic: "held/one" } }, null, [], { bytes: [] }), "held/one");

  const read = unwrap({ value: "some/topic" }, t.link(target as any), (topic, got) => ({ topic, got }));
  assert.deepEqual(read, { topic: "some/topic", got: target });
  // A link whose type is only a placeholder still resolves through the field's own target.
  const blank = {};
  assert.deepEqual(unwrap({ value: "x/y" }, t.link(blank as any), (topic, got) => ({ topic, got })), {
    topic: "x/y",
    got: blank,
  });
});

test("the text form writes big integers as their digits", () => {
  assert.equal(stringify(2n), "2");
  assert.equal(stringify([1n, "a", null]), '[1,"a",null]');
  assert.equal(stringify({ a: 12345678901234567890n }), '{"a":12345678901234567890}');
  assert.equal(wrap(null, Place as any), '{"value":null}');
  // Bytes that had to be marked say where they were.
  assert.equal(wrap({ latitude: 1 }, Place as any), '{"value":{"latitude":1,"blob":""},"marks":{"bytes":[["blob"]]}}');
});

test("the errors name what failed", () => {
  const rpc = new RpcError("ValueError", "no");
  assert.equal(rpc.kind, "ValueError");
  assert.equal(rpc.name, "RpcError");
  assert.equal(rpc.message, "no");
  assert.ok(rpc instanceof Error);
  const timed = new TimeoutError("nobody answered");
  assert.equal(timed.name, "TimeoutError");
  assert.match(timed.message, /nobody answered/);
});

/** A struct used as a field of its own, so one value travels inside another. */
const Inner = {
  isStruct: true as const,
  name: "Inner",
  isFrozen: false,
  tag: "!Inner",
  fieldMap: { latitude: t.float(), blob: t.bytes() },
};

test("a schema says every kind, and leaves out the fields that don't travel", () => {
  const built = new SchemaBuilder();
  assert.deepEqual(built.resolve(t.bool()), { type: "boolean" });
  assert.deepEqual(built.resolve(new Field("any")), {});
  // A field that skips the sync isn't in `properties` at all, and an optional widens its own type.
  assert.deepEqual(Object.keys(built.properties({ kept: t.int(), hidden: t.int().skipSync() }, true)), ["kept"]);
  assert.deepEqual(built.resolve(t.str().optional()), { type: ["string", "null"] });
  // A struct is a $ref, so `optional` wraps it in an anyOf instead of widening a type.
  const structField = new Field("struct", Inner as any).optional();
  const wrappedRef: any = (new SchemaBuilder().resolve(structField) as any).anyOf[0];
  assert.deepEqual(wrappedRef, { $ref: "#/$defs/Inner" });
});

test("a struct inside a field has its own defaults and travels as one value", () => {
  const nested = new Field("struct", Inner);
  assert.deepEqual(defaultOf(nested), { latitude: 0, blob: new Uint8Array() });
  const text = wrap({ latitude: 1.5, blob: new Uint8Array([7]) }, nested);
  const back: any = unwrap(parse(text), nested, () => null);
  assert.equal(back.latitude, 1.5);
  assert.deepEqual(back.blob, new Uint8Array([7]));
});

test("a link in a struct comes back through the reader's own link function", () => {
  const withLink = { ...Inner, name: "Garage", fieldMap: { spot: t.link(Inner as any) } };
  const back: any = unwrap({ value: { spot: "some/topic" } }, withLink, (topic, target) => ({ topic, target }));
  assert.equal(back.spot.topic, "some/topic");
});
