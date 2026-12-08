// Fields that hold other syncable objects, which travel as links: an owner writing one in every form
// it accepts, a mirror writing one to an object Python owns, collections of them, a mirror that
// leaves them links, and a type that links to itself. The Python copy of the types is `Yard`, `Twin`
// and `Battery` in `ts/test/peers/peer.py`.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { Link, ObjectNotFound, TimeoutError, synq, t } from "../src/index.js";
import { network, python, until, type Net, type Proc } from "./net.js";

const YARD_ID = "c8f1a63d-4b7e-49c2-a0d5-7e3b9f214c8a:1";
const TWIN_ID = "6d0b8f24-3a5c-47e1-9b6d-8c2f4a0e5b73:1";

let net: Net;
let peer: Proc;

/** The peer's own Battery, typed by the schema it serves: what a mirror of `py/b1` is. */
let Battery: any;
/** The same type id declared here, with no remote methods, so this file can own one. */
let Cell: any;
/** A copy of Python's `Yard`: one link field, a list of them and a map of them. */
let Yard: any;
/** What a copy of `Yard` couldn't read, as [path, message]. */
const bad: [string, string][] = [];
/** A copy of Python's `Twin`, which links to its own type. */
let Twin: any;

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

/** Ask the peer for a field until it reads what `want` accepts, so a write has time to cross. */
async function readBack(name: string, field: string, want: (got: any) => boolean, ms = 8000): Promise<any> {
  const deadline = Date.now() + ms;
  for (;;) {
    const got = await ask({ op: "get", name, field }, "value");
    if (want(got)) return got;
    if (Date.now() > deadline) throw new Error(`${name}.${field} read ${JSON.stringify(got)}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

/** A copy that follows links holds the target object: the peer names it by its topic. */
const followed = (topic: string) => (got: any) => got !== null && got.object === topic;

/** A copy that doesn't, or an owner, holds the link itself. */
const linked = (topic: string) => (got: any) => got !== null && got.link === topic;

async function close(...objects: object[]) {
  for (const o of objects) await (o as any)[Symbol.asyncDispose]();
}

before(async () => {
  net = await network();
  peer = await python(net, "peer");
  const schemas = await peer.expect("schema");
  Battery = synq.fromSchema(schemas.Battery);
  Cell = synq.type("Battery", { id: schemas.Battery.$id }).fields({ voltage: t.float().default(12.5), label: t.str() });
  Yard = synq.type("Yard", { id: YARD_ID }).fields({
    name: t.str(),
    device: t.link(Cell).optional(),
    spares: t.list(t.link(Cell)),
    spots: t.map(t.link(Cell)),
  });
  // A link to the type itself: the field needs the type, so the declaration takes two steps.
  Twin = synq.type("Twin", { id: TWIN_ID }).fields({ label: t.str() });
  Twin = Twin.fields({ other: t.link(Twin).optional() });
  await synq.open({ connect: net.ws, baseTopic: "ts", callTimeout: 3000 });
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

test("an owner's link field takes an object, a Link or nothing, and Python reads the topic", async () => {
  const yard = await Yard.own("./yard", { name: "home" });
  const b1 = await Cell.own("./b1", { voltage: 3.2 });
  const b2 = await Cell.own("./b2", { voltage: 1.5 });
  // Two copies on the Python side: one follows the links it's given, one keeps them as links.
  await ask({ op: "mirror", type: "Yard", name: "py", topic: "ts/yard" });
  await ask({ op: "mirror", type: "Yard", name: "raw", topic: "ts/yard", followLinks: false });
  await ask({ op: "alive", name: "py", alive: true }, "alive");

  // An object owned here: what crosses is its topic, and a following copy resolves it.
  (yard as any).device = b1;
  assert.ok(followed("ts/b1")(await readBack("py", "device", followed("ts/b1"))));
  assert.ok(linked("ts/b1")(await readBack("raw", "device", linked("ts/b1"))));

  // A Link of one's own: the same wire value, with no object behind it here.
  (yard as any).device = new Link("ts/b2");
  assert.ok(followed("ts/b2")(await readBack("py", "device", followed("ts/b2"))));

  // A mirror of an object Python owns: the link is to Python's topic, and it resolves there.
  await ask({ op: "own", type: "Battery", name: "pb", topic: "b1", values: { voltage: 9.75 } });
  const mirrored = await Battery.mirror("py/b1");
  (yard as any).device = mirrored;
  assert.ok(followed("py/b1")(await readBack("py", "device", followed("py/b1"))));

  // A list of links and a map of them, in both kinds of copy.
  (yard as any).spares = [b1, new Link("ts/b2")];
  const spares = await readBack("raw", "spares", (got) => Array.isArray(got) && got.length === 2);
  assert.deepEqual(spares, [{ link: "ts/b1" }, { link: "ts/b2" }]);
  await readBack("py", "spares", (got) => Array.isArray(got) && got.every((v: any) => v?.object !== undefined));
  assert.deepEqual((await ask({ op: "get", name: "py", field: "spares" }, "value")).map((v: any) => v?.object), [
    "ts/b1",
    "ts/b2",
  ]);

  (yard as any).spots = { first: b2 };
  assert.deepEqual(await readBack("raw", "spots", (got) => got !== null && Object.keys(got).length === 1), {
    first: { link: "ts/b2" },
  });

  // Nothing clears the field, and an empty collection clears that one.
  (yard as any).device = null;
  assert.equal(await readBack("py", "device", (got) => got === null), null);
  (yard as any).spares = [];
  assert.deepEqual(await readBack("raw", "spares", (got) => Array.isArray(got) && got.length === 0), []);

  await close(yard, b1, b2, mirrored);
});

test("several fields naming one topic hold one shared mirror", async () => {
  // Python pins this shape in `tests/test_links.py::test_a_mirror_follows_links`; TypeScript had no pin
  // for it (#dc046ec). One state fetch per topic per copy, so every field pointing at that topic ends up
  // with the same mirror - and one owner put reaches all of them.
  const cell = await Cell.own("./nodup5d", { voltage: 3.9 }); // live before the owner writes the links
  const yard = await Yard.own("./yard5d", { name: "share" });
  (yard as any).device = new Link("ts/nodup5d");
  (yard as any).spots = { a: new Link("ts/nodup5d") };
  const copy = (await Yard.mirror("ts/yard5d")) as any;
  await until(() => copy.device?.voltage === 3.9 && copy.spots?.a?.voltage === 3.9, 15000);
  assert.ok(copy.device === copy.spots.a, "one topic should give one mirror, however many fields name it");

  cell.voltage = 4.2; // the shared mirror is subscribed once, not once per field
  await until(() => copy.spots?.a?.voltage === 4.2, 10000);
  assert.equal(copy.device.voltage, 4.2);

  await close(yard, copy, cell);
});

test("two map entries naming one topic share a placeholder, and one rebind fills both", async () => {
  // #adfde90 pinned this shape for list entries; the map form is what a keyed registry writes
  // (#4b5bf4a). One state fetch per topic per field, so one placeholder stands in for both keys.
  const yard = await Yard.own("./yarddup4b", { name: "dup" });
  (yard as any).spots = { a: new Link("ts/nodup4b"), b: new Link("ts/nodup4b") };
  const copy = (await Yard.mirror("ts/yarddup4b")) as any;
  await until(
    () => copy.spots?.a instanceof ObjectNotFound && copy.spots?.b instanceof ObjectNotFound,
    15000,
  );
  assert.ok(copy.spots.a === copy.spots.b, "both keys should hold one placeholder");

  const cell = await Cell.own("./nodup4b", { voltage: 4.4 }); // the topic gains an owner
  await (copy.spots.a as any).rebind();
  // Rebinding one key fills the other too: both entries name one topic, so they take one mirror.
  await until(() => copy.spots.b?.voltage === 4.4 && copy.spots.a?.voltage === 4.4, 12000);
  assert.equal(copy.spots.a.voltage, 4.4);
  assert.equal(copy.spots.b.voltage, 4.4);

  await close(yard, copy, cell);
});

test("rebinding two fields that name one topic reuses the mirror the first fetch made", async () => {
  // Python opened a second copy of the topic here until #6833514; TypeScript reused one, which is the
  // rule the guide states for state that arrives (#dc046ec). Each field keeps its own placeholder while
  // nobody serves the topic (#cddf760), so both fields are rebound - and the second rebind adds nothing.
  const yard = await Yard.own("./yardreuse9", { name: "reuse" });
  (yard as any).device = new Link("ts/noreuse9");
  (yard as any).spots = { a: new Link("ts/noreuse9") };
  const copy = (await Yard.mirror("ts/yardreuse9")) as any;
  await until(
    () => copy.device instanceof ObjectNotFound && copy.spots?.a instanceof ObjectNotFound,
    15000,
  );

  const cell = await Cell.own("./noreuse9", { voltage: 3.4 }); // the topic gains an owner
  const first = await (copy.device as any).rebind();
  assert.equal(first.voltage, 3.4);
  const second = await (copy.spots.a as any).rebind();
  assert.ok(second === first, "the second rebind opened a second copy of one topic");

  cell.voltage = 3.6; // one subscription serves both places
  await until(() => copy.device?.voltage === 3.6 && copy.spots?.a?.voltage === 3.6, 12000);

  await close(yard, copy, cell);
});

test("a refusal at open is answerable by rebinding", async () => {
  // The bad link sits in the owner's state before this mirror opens, so `onBadData` can never have
  // heard about it: the follow finishes inside `mirror()` (#577833e). Asking is what answers it.
  await ask({ op: "own", type: "Twin", name: "tz1", topic: "tz1", values: { label: "wrong" } });
  await ask({ op: "own", type: "Yard", name: "yz", topic: "yardz", values: { name: "open" } });
  const writer = (await Yard.mirror("py/yardz")) as any;
  (writer as any).device = new Link("py/tz1"); // the owner now holds a link to another type
  let atOwner: any = null; // poll the owner: a write carries no confirmation of its own (#8f8fdcd)
  for (let i = 0; i < 30 && atOwner?.link !== "py/tz1"; i++) {
    atOwner = await ask({ op: "get", name: "yz", field: "device" }, "value");
    await new Promise((r) => setTimeout(r, 200));
  }
  assert.equal(atOwner?.link, "py/tz1", JSON.stringify(atOwner)); // the owner holds the bad link

  const fresh = (await Yard.mirror("py/yardz")) as any;
  await until(() => fresh.device instanceof ObjectNotFound, 12000); // refused while opening
  assert.equal(fresh.device.topic, "py/tz1");

  let failure: any = null;
  try {
    await (fresh.device as any).rebind(); // the placeholder carries no reason of its own (#577833e)
  } catch (e) {
    failure = e;
  }
  assert.ok(failure instanceof TimeoutError, String(failure?.constructor?.name));
  assert.match(failure.message, /wrong type/); // both type ids are named, as in Python's message
  assert.equal(failure.refused, failure.message.slice("py/tz1: ".length)); // structured for callers
  await close(writer, fresh);
});

test("an object closed here keeps its values and says nobody answers", async () => {
  // The shape both bindings agree on, including what a copy says after this session closes it:
  // nobody answers through a handle that is gone (#13d5bd1). `hasListeners()` is still unpinned.
  await ask({ op: "own", type: "Battery", name: "bf1", topic: "bf1", values: { voltage: 6.5 } });
  await ask({ op: "own", type: "Yard", name: "yf", topic: "yardf", values: { name: "close" } });
  const mirror = (await Yard.mirror("py/yardf")) as any;
  const copy = (await Cell.mirror("py/bf1")) as any;
  await until(() => copy.voltage === 6.5, 12000);
  mirror.spares = [copy];
  assert.ok(mirror.spares[0] === copy, "the entry is the object handed over (#8f8fdcd)");

  await ask({ op: "close", name: "bf1" }); // whoever serves that topic goes away
  await until(() => mirror.spares[0]?.synq?.alive === false, 12000); // the entry says nobody answers
  assert.equal(mirror.spares[0].voltage, 6.5); // and its values stay (#53a188b)

  await copy.synq.close(); // this session closes the copy it placed
  assert.equal(mirror.spares[0].voltage, 6.5); // closing stops serving, not reading
  assert.equal(mirror.spares[0].synq.alive, false); // a copy closed here answers for nothing (#13d5bd1)

  const owned = await Cell.own("./zclose2", { voltage: 1.25 });
  assert.equal(owned.synq.alive, true); // an owner answers for itself...
  await owned.synq.close();
  assert.equal(owned.voltage, 1.25); // ...its fields still read after a close here...
  assert.equal(owned.synq.alive, true); // ...and it keeps saying it answers (#23f01b4)

  await close(mirror);
});

test("a mirror that writes an object keeps that object", async () => {
  // A link a mirror writes stays inert (#1d8222c); an object keeps being that object, live.
  await ask({ op: "own", type: "Battery", name: "bd1", topic: "bd1", values: { voltage: 5.2 } });
  await ask({ op: "own", type: "Yard", name: "yd", topic: "yardd", values: { name: "obj" } });
  const mirror = (await Yard.mirror("py/yardd")) as any;

  const owned = await Cell.own("./bdlocal", { voltage: 1.5 }); // owned here, placed into a list
  mirror.spares = [owned];
  assert.ok(mirror.spares[0] === owned, "the entry should be the object itself");
  assert.equal(mirror.spares[0].voltage, 1.5); // it carries state at once, unlike a written Link

  owned.voltage = 2.75; // this session owns that object, so a put here reaches the entry
  await until(() => mirror.spares[0]?.voltage === 2.75, 6000); // #8f8fdcd: the entry stays live

  const mirrored = await Cell.mirror("py/bd1"); // owned in Python, placed into a map
  mirror.spots = { one: mirrored };
  assert.ok(mirror.spots.one === mirrored, "the map entry should be the object itself");
  assert.equal(mirror.spots.one.voltage, 5.2);

  // Poll the owner's value: reading once right after a write can land before the patch (#8f8fdcd).
  const untilValue = async (field: string, want: unknown) => {
    let got: unknown = null;
    for (let i = 0; i < 20; i++) {
      got = await ask({ op: "get", name: "yd", field }, "value");
      if (JSON.stringify(got) === JSON.stringify(want)) return got;
      await new Promise((r) => setTimeout(r, 300));
    }
    return got; // the assertion below reports what the owner really holds
  };
  assert.deepEqual(await untilValue("spares", [{ link: "ts/bdlocal" }]), [{ link: "ts/bdlocal" }]);
  assert.deepEqual(await untilValue("spots", { one: { link: "py/bd1" } }), { one: { link: "py/bd1" } });

  const later = (await Yard.mirror("py/yardd")) as any;
  await until(() => later.spares[0]?.voltage === 2.75 && later.spots?.one?.voltage === 5.2, 8000);
  assert.ok(!(later.spares[0] instanceof Link), later.spares[0]?.constructor?.name);
  await close(mirror, later, owned, mirrored);
});

test("a mirror that writes an entry keeps the Link in the collection", async () => {
  // A written entry is not followed on the writing side, exactly as a single link field is not.
  await ask({ op: "own", type: "Battery", name: "ba2", topic: "ba2", values: { voltage: 4.1 } });
  await ask({ op: "own", type: "Yard", name: "yb", topic: "yardb", values: { name: "col" } });
  const mirror = (await Yard.mirror("py/yardb")) as any;
  (mirror as any).spares = [new Link("py/ba2")];
  assert.ok(mirror.spares[0] instanceof Link, mirror.spares[0]?.constructor?.name);
  assert.equal(mirror.spares[0].topic, "py/ba2");

  await new Promise((r) => setTimeout(r, 1500)); // no follow is coming on this side (#6880f97)
  const written: { topic?: string; voltage?: number } = mirror.spares[0]; // still the link, not state
  assert.ok(mirror.spares[0] instanceof Link, mirror.spares[0]?.constructor?.name);
  assert.equal(written.topic, "py/ba2");
  assert.equal(written.voltage, undefined);
  const atOwner = await ask({ op: "get", name: "yb", field: "spares" }, "value");
  assert.deepEqual(atOwner, [{ link: "py/ba2" }], JSON.stringify(atOwner)); // published as written

  const later = (await Yard.mirror("py/yardb")) as any;
  await until(() => later.spares[0]?.voltage === 4.1, 8000); // a mirror opened later follows the entry
  assert.ok(!(later.spares[0] instanceof Link), later.spares[0]?.constructor?.name);
  await close(mirror, later);
});

test("a mirror that writes a good link keeps the Link itself", async () => {
  // The target is alive and of the right type, and following still happens on the fetch side only.
  await ask({ op: "own", type: "Battery", name: "ba0", topic: "ba0", values: { voltage: 3.4 } });
  await ask({ op: "own", type: "Yard", name: "ya", topic: "yarda", values: { name: "good" } });
  const mirror = (await Yard.mirror("py/yarda")) as any;
  (mirror as any).device = new Link("py/ba0");
  assert.ok(mirror.device instanceof Link, mirror.device?.constructor?.name);
  assert.equal(mirror.device.topic, "py/ba0");

  await new Promise((r) => setTimeout(r, 1500)); // nothing follows a write on the writing side
  assert.ok(mirror.device instanceof Link, mirror.device?.constructor?.name);
  assert.equal(mirror.device.voltage, undefined); // #1d8222c: the writer holds the link, not an object
  const atOwner = await ask({ op: "get", name: "ya", field: "device" }, "value");
  assert.deepEqual(atOwner, { link: "py/ba0" }, JSON.stringify(atOwner));

  const later = (await Yard.mirror("py/yarda")) as any;
  await until(() => later.device?.voltage === 3.4, 8000); // a mirror opened later follows and fetches
  assert.ok(!(later.device instanceof Link), later.device?.constructor?.name);
  await close(mirror, later);
});

test("a mirror that writes a refused link never hears about it", async () => {
  // Following happens on the mirror side of a fetch, so a write here is never checked against types.
  await ask({ op: "own", type: "Twin", name: "tw12", topic: "tw12", values: { label: "wrong" } });
  await ask({ op: "own", type: "Yard", name: "yc", topic: "yardc", values: { name: "write" } });
  const mirror = (await Yard.mirror("py/yardc")) as any;
  const writer: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => writer.push([path, reason]));

  (mirror as any).device = new Link("py/tw12");
  const atOwner = await readBack("yc", "device", linked("py/tw12")); // the owner keeps the link
  assert.deepEqual(atOwner, { link: "py/tw12" }, JSON.stringify(atOwner));
  await new Promise((r) => setTimeout(r, 1500));
  assert.ok(mirror.device instanceof Link, mirror.device?.constructor?.name); // not a placeholder
  assert.equal(mirror.device.topic, "py/tw12");
  assert.deepEqual(writer, [], JSON.stringify(writer)); // nothing refuses on the writing side (#72530da)

  const later = (await Yard.mirror("py/yardc")) as any;
  const seen: [string, string][] = [];
  later.synq.onBadData((path: string, reason: string) => seen.push([path, reason]));
  await until(() => later.device instanceof ObjectNotFound, 20000); // a later mirror gets one
  assert.equal(later.device.topic, "py/tw12");
  await assert.rejects(() => later.device.rebind(), /wrong type/); // the reason is there for the asking
  await new Promise((r) => setTimeout(r, 1000));
  assert.deepEqual(seen, [], JSON.stringify(seen)); // no notice was observable: #577833e
  await close(mirror, later);
});

test("a mirror writes a link field of an object Python owns", async () => {
  await ask({ op: "own", type: "Yard", name: "y", topic: "yard", values: { name: "north" } });
  const mirror = await Yard.mirror("py/yard");

  // A link to an object this process owns, given as the object itself: the write reaches the owner.
  const local = await Cell.own("./b7", { voltage: 2.5 });
  (mirror as any).device = local;
  assert.ok(linked("ts/b7")(await readBack("y", "device", linked("ts/b7"))));

  // And as a Link, which is the same write.
  (mirror as any).device = new Link("ts/b8");
  assert.ok(linked("ts/b8")(await readBack("y", "device", linked("ts/b8"))));

  // A link in a list written by the mirror reaches the owner too.
  (mirror as any).spares = [local];
  assert.deepEqual(await readBack("y", "spares", (got) => Array.isArray(got) && got.length === 1), [{ link: "ts/b7" }]);

  await close(mirror, local);
});

test("a mirror that leaves links alone keeps them as Links", async () => {
  const unfollowed = await Yard.mirror("py/yard", { followLinks: false });
  await until(() => (unfollowed as any).name === "north", 8000);

  // The owner's link field changes; this copy takes the link and resolves nothing.
  await ask({ op: "set", name: "y", field: "device", value: { link: "py/b1" } });
  await until(() => (unfollowed as any).device instanceof Link && (unfollowed as any).device.topic === "py/b1");
  assert.equal((unfollowed as any).device.voltage, undefined, "the field holds a Link, not a mirror");

  // Resolving it by hand gets the object, with its state.
  const resolved = await (unfollowed as any).device.resolve(Battery);
  assert.equal(resolved.voltage, 9.75);

  await close(unfollowed, resolved);
});

test("a followed link's field keeps the old object until the new one has its state", async () => {
  await ask({ op: "own", type: "Battery", name: "b2", topic: "b2", values: { voltage: 5.5 } });
  await ask({ op: "set", name: "y", field: "device", value: { link: "py/b2" } });
  const mirror = await Yard.mirror("py/yard");
  await until(() => (mirror as any).device?.voltage === 5.5, 8000);
  const old = (mirror as any).device;

  // Point the field at a topic nobody answers. Following it takes this session's call timeout,
  // and all that while the field holds what it had: a reader never sees a bare link in between.
  await ask({ op: "set", name: "y", field: "device", value: { link: "py/gone" } });
  await readBack("y", "device", linked("py/gone"));
  assert.equal((mirror as any).device, old, "the field kept the old mirror while the new one was fetched");

  // When the try fails the placeholder takes its place; `rebind` fills that same place in.
  await until(() => (mirror as any).device instanceof ObjectNotFound, 8000);
  const gone = (mirror as any).device;
  assert.equal(gone.topic, "py/gone");
  await ask({ op: "own", type: "Battery", name: "gone", topic: "gone", values: { voltage: 4.25 } });
  const rebound = await gone.rebind();
  assert.equal(rebound.voltage, 4.25);
  assert.equal((mirror as any).device, rebound, "rebind put the mirror in the field it replaced");

  await close(mirror, old, rebound);
});

test("a link to the wrong type is refused, and reported where it sits", async () => {
  await ask({ op: "own", type: "Twin", name: "tw", topic: "tw", values: { label: "wrong" } });
  const mirror = await Yard.mirror("py/yard");
  (mirror as any).synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  // `device` should hold a Battery and now points at a Twin. The state fetch names the type it
  // wants, so the owner of `py/tw` refuses it (`Route::Rehydrate`): nothing of the Twin is applied,
  // the field holds a placeholder you can rebind, and the reason reaches this object's bad-data
  // handler at the path of the link (#388893e).
  await ask({ op: "set", name: "y", field: "device", value: { link: "py/tw" } });
  await until(
    () => (mirror as any).device instanceof ObjectNotFound && bad.length > 0,
    12000,
  );
  const [path, reason] = bad[0];
  assert.equal(path, "device");
  assert.match(reason, /wrong type/);
  // What serves the topic is the Twin; what was asked for is the Battery the field names.
  assert.ok(reason.includes(TWIN_ID), reason);
  assert.ok(reason.includes("3f1c9a2e-5b7d-4e8f-a1c3-6d9b2e4f7a10"), reason);

  await close(mirror);
});

test("a mirror of a topic serving another type fails with the owner's reason", async () => {
  // `py/tw` holds a Twin, asked for here as a Battery. The owner refuses the state fetch
  // (#388893e), and the failure says so instead of reading like a bare timeout: the core's reason is
  // in the message and on `refused`, which is what a caller that wants to recover keys on.
  const failure = await Battery.mirror("py/tw").then(
    () => null,
    (e: unknown) => e,
  );
  assert.ok(failure instanceof TimeoutError, "the mirror opened when it should not have");
  assert.match(failure.message, /wrong type/);
  const why = failure.refused ?? "";
  assert.match(why, /py\/tw serves/);
  assert.ok(why.includes(TWIN_ID), why); // what serves the topic
  assert.ok(why.includes("3f1c9a2e-5b7d-4e8f-a1c3-6d9b2e4f7a10"), why); // what was asked for
});

test("a collection entry reads alive again when another type takes its topic", async () => {
  // Sharp edge, recorded: `alive` speaks for the key, and every entry watches that key itself.
  await ask({ op: "own", type: "Battery", name: "ba1", topic: "ba1", values: { voltage: 1.9 } });
  await ask({ op: "own", type: "Yard", name: "y8", topic: "yard8", values: { name: "eight" } });
  await ask({ op: "set", name: "y8", field: "spares", value: [{ link: "py/ba1" }] });
  await ask({ op: "set", name: "y8", field: "spots", value: { first: { link: "py/ba1" } } });
  const mirror = (await Yard.mirror("py/yard8")) as any;
  await until(() => mirror.spares[0]?.voltage === 1.9 && mirror.spots.first?.voltage === 1.9, 20000);
  const bad: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  await ask({ op: "close", name: "ba1" });
  await until(() => !mirror.spares[0].synq.alive && !mirror.spots.first.synq.alive, 20000);
  assert.equal(mirror.spares[0].voltage, 1.9);
  assert.equal(mirror.spots.first.voltage, 1.9);

  // A foreign holder takes that topic: liveliness returns for the key, and both entries follow it.
  await ask({ op: "own", type: "Twin", name: "tw11", topic: "ba1", values: { label: "eight" } });
  await until(() => mirror.spares[0].synq.alive && mirror.spots.first.synq.alive, 8000); // #4f9dcbb
  for (const entry of [mirror.spares[0], mirror.spots.first]) {
    assert.equal(entry.voltage, 1.9); // still the values of a Battery that closed
    assert.equal(typeof entry.rebind, "undefined"); // only a placeholder can be rebound
  }
  await new Promise((r) => setTimeout(r, 1000));
  assert.deepEqual(bad, [], JSON.stringify(bad)); // nothing fetched, so nothing to report (#df16478)
  await close(mirror);
});

test("a collection entry adopts a new owner of its own type", async () => {
  // One Battery topic linked from Yard.spares[0] and from Yard.spots.first, then taken over.
  await ask({ op: "own", type: "Battery", name: "ba8", topic: "ba8", values: { voltage: 1.5 } });
  await ask({ op: "own", type: "Yard", name: "y7", topic: "yard7", values: { name: "seven" } });
  await ask({ op: "set", name: "y7", field: "spares", value: [{ link: "py/ba8" }] });
  await ask({ op: "set", name: "y7", field: "spots", value: { first: { link: "py/ba8" } } });
  const mirror = (await Yard.mirror("py/yard7")) as any;
  await until(() => mirror.spares[0]?.voltage === 1.5 && mirror.spots.first?.voltage === 1.5, 20000);
  const bad: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  await ask({ op: "close", name: "ba8" });
  // Each entry watches its own key, so each says it is stale (#53a188b at collection depth).
  await until(() => !mirror.spares[0].synq.alive && !mirror.spots.first.synq.alive, 20000);
  assert.equal(mirror.spares[0].voltage, 1.5);
  assert.equal(mirror.spots.first.voltage, 1.5);

  await ask({ op: "own", type: "Battery", name: "ba8b", topic: "ba8", values: { voltage: 2.6 } });
  await until(() => mirror.spares[0]?.voltage === 2.6, 5000); // both entries take the new owner
  await until(() => mirror.spots.first?.voltage === 2.6, 5000);
  assert.equal(mirror.spares[0].synq.alive, true);
  assert.equal(mirror.spots.first.synq.alive, true);

  await ask({ op: "set", name: "ba8b", field: "voltage", value: 3.0 });
  await until(() => mirror.spares[0]?.voltage === 3.0 && mirror.spots.first?.voltage === 3.0, 5000);
  assert.deepEqual(bad, [], JSON.stringify(bad)); // a takeover is not bad data (#cbc5049)
  await close(mirror);
});

test("an orphaned copy adopts a new owner of its own type", async () => {
  // The Battery at py/ba3 closed and left the copy stale; another Battery takes that same topic.
  await ask({ op: "own", type: "Battery", name: "ba3", topic: "ba3", values: { voltage: 1.2 } });
  await ask({ op: "own", type: "Yard", name: "y3", topic: "yard3", values: { name: "three" } });
  await ask({ op: "set", name: "y3", field: "device", value: { link: "py/ba3" } });
  const mirror = (await Yard.mirror("py/yard3")) as any;
  await until(() => mirror.device?.voltage === 1.2, 20000); // a value that only travels with state
  const bad: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  await ask({ op: "close", name: "ba3" });
  await until(() => mirror.device.synq.alive === false, 20000); // stale but kept (#53a188b)
  assert.equal(mirror.device.voltage, 1.2);

  await ask({ op: "own", type: "Battery", name: "ba3b", topic: "ba3", values: { voltage: 2.4 } });
  await until(() => mirror.device?.voltage === 2.4, 5000); // the new owner writes into that copy
  assert.equal(mirror.device.synq.alive, true);

  await ask({ op: "set", name: "ba3b", field: "voltage", value: 2.9 });
  await until(() => mirror.device?.voltage === 2.9, 5000); // and the copy keeps following it
  assert.deepEqual(bad, [], JSON.stringify(bad)); // a takeover is not bad data (#7ac6839)
  await close(mirror);
});

test("a kept copy reads alive again when another type takes its topic", async () => {
  // Today's semantics, sharp edge included: `alive` speaks for the key, not for what was copied.
  await ask({ op: "own", type: "Battery", name: "ba4", topic: "ba4", values: { voltage: 1.7 } });
  await ask({ op: "own", type: "Yard", name: "y4", topic: "yard4", values: { name: "four" } });
  await ask({ op: "set", name: "y4", field: "device", value: { link: "py/ba4" } });
  const mirror = (await Yard.mirror("py/yard4")) as any;
  await until(() => mirror.device?.voltage === 1.7, 20000); // a value that only travels with state
  const bad: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  await ask({ op: "close", name: "ba4" });
  await until(() => mirror.device.synq.alive === false, 20000); // the copy says it is stale (#53a188b)
  assert.equal(mirror.device.voltage, 1.7);

  // A foreign holder takes that topic, and liveliness for the key comes back for it.
  await ask({ op: "own", type: "Twin", name: "tw8", topic: "ba4", values: { label: "four" } });
  await until(() => mirror.device.synq.alive === true, 20000); // what #4f9dcbb asks about
  assert.equal(mirror.device.voltage, 1.7); // still the values of an object that closed
  await new Promise((r) => setTimeout(r, 1000));
  assert.deepEqual(bad, [], JSON.stringify(bad)); // nothing fetched, so nothing to report (#3b70cbf)

  // A live copy has no `rebind`, so a reader asks again: the fetch names the type it wants (#4f9dcbb).
  await assert.rejects(() => Cell.mirror("py/ba4"), /wrong type/);
  await close(mirror);
});

test("a placeholder whose topic is taken by another type keeps its placeholder", async () => {
  // The Battery at py/ba5 lived and closed, so `device` holds a placeholder for that topic.
  await ask({ op: "own", type: "Battery", name: "ba5", topic: "ba5", values: { voltage: 1.1 } });
  await ask({ op: "close", name: "ba5" });
  await ask({ op: "own", type: "Yard", name: "y5", topic: "yard5", values: { name: "five" } });
  await ask({ op: "set", name: "y5", field: "device", value: { link: "py/ba5" } });
  const mirror = (await Yard.mirror("py/yard5")) as any;
  await until(() => mirror.device instanceof ObjectNotFound, 20000);
  const bad: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  // Another type takes the topic. A placeholder isn't retried on its own, so nothing is reported.
  await ask({ op: "own", type: "Twin", name: "tw9", topic: "ba5", values: { label: "five" } });
  await new Promise((r) => setTimeout(r, 2000));
  assert.deepEqual(bad, [], JSON.stringify(bad));

  let why = "";
  try {
    await mirror.device.rebind();
  } catch (e) {
    if (!(e instanceof TimeoutError)) throw e;
    why = String(e.refused ?? e.message); // the owner's reason, as #27dd610 reads it
  }
  assert.match(why, /wrong type/); // ...and only an explicit rebind ever learns it (#93739d7)
  assert.match(why, /6d0b8f24-3a5c-47e1-9b6d-8c2f4a0e5b73/); // the type serving the topic now
  assert.match(why, /3f1c9a2e-5b7d-4e8f-a1c3-6d9b2e4f7a10/); // the type the field asked for
  assert.ok(mirror.device instanceof ObjectNotFound); // the placeholder stays where it was
  await close(mirror);
});

test("a placeholder left by a closed target rebinds to the next owner at that topic", async () => {
  // The Python target lives first and then closes, so the topic carries the trail of a live object.
  await ask({ op: "own", type: "Battery", name: "ba6", topic: "ba6", values: { voltage: 1.1 } });
  await ask({ op: "close", name: "ba6" });
  await ask({ op: "own", type: "Yard", name: "y6", topic: "yard6", values: { name: "six" } });
  await ask({ op: "set", name: "y6", field: "device", value: { link: "py/ba6" } });
  const mirror = (await Yard.mirror("py/yard6")) as any;
  await until(() => mirror.device instanceof ObjectNotFound, 20000);
  assert.equal(mirror.device.topic, "py/ba6"); // a placeholder naming the topic, as in Python

  await ask({ op: "own", type: "Battery", name: "ba7", topic: "ba6", values: { voltage: 2.2 } });
  const found = await mirror.device.rebind();
  assert.equal(found.voltage, 2.2); // the new owner's state arrives in the field too (#5862284)
  assert.equal(mirror.device.voltage, 2.2);
  await close(mirror);
});

test("a followed link keeps its mirror when the owner goes away", async () => {
  // Python owns both ends: the Battery at py/ba9 that `device` links to, and the Yard holding it.
  await ask({ op: "own", type: "Battery", name: "ba9", topic: "ba9", values: { voltage: 3.1 } });
  await ask({ op: "own", type: "Yard", name: "y9", topic: "yard9", values: { name: "nine" } });
  await ask({ op: "set", name: "y9", field: "device", value: { link: "py/ba9" } });
  const mirror = (await Yard.mirror("py/yard9")) as any;
  const bad: [string, string][] = [];
  mirror.synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  // Gate on the value that only arrives with state: a linked mirror stands before its fetch ends.
  await until(() => mirror.device?.voltage === 3.1, 20000);
  await ask({ op: "close", name: "ba9" });
  await until(() => mirror.device.synq.alive === false, 20000);
  assert.equal(mirror.device.voltage, 3.1); // the last value it had, kept

  await new Promise((r) => setTimeout(r, 1000));
  assert.deepEqual(bad, [], JSON.stringify(bad)); // a target that goes away is not bad data (#53a188b)
  await close(mirror);
});

test("a refused link inside a collection is a placeholder at its slot", async () => {
  await ask({ op: "own", type: "Twin", name: "tw8", topic: "tw8", values: { label: "x" } });
  await ask({ op: "own", type: "Yard", name: "y3", topic: "yard3", values: { name: "three" } });
  const mirror = await Yard.mirror("py/yard3");
  const refused: [string, string][] = [];
  (mirror as any).synq.onBadData((path: string, reason: string) => refused.push([path, reason]));

  // Python's owner puts a list and a map whose entries point at a Twin, asked for as a Cell. A
  // collection travels as one value, so the path named is the field's own (#388893e).
  await ask({ op: "set", name: "y3", field: "spares", value: [{ link: "py/tw8" }] });
  await ask({ op: "set", name: "y3", field: "spots", value: { first: { link: "py/tw8" } } });
  await until(
    () =>
      (mirror as any).spares[0] instanceof ObjectNotFound &&
      (mirror as any).spots.first instanceof ObjectNotFound,
    20000,
  );
  const paths = refused.map((r) => r[0]).sort();
  assert.deepEqual(paths, ["spares", "spots"], JSON.stringify(refused));
  for (const [, reason] of refused) {
    assert.match(reason, /wrong type/);
    assert.ok(reason.includes(TWIN_ID), reason); // what serves the topic
  }

  // Rebinding tries the fetch again, and it is refused again: the slot keeps a placeholder.
  const gone = (mirror as any).spares[0];
  await assert.rejects(() => gone.rebind(), /wrong type/);
  await close(mirror);
});

test("a placeholder made by hand mirrors its topic when rebound", async () => {
  // A not-found placeholder carried from elsewhere has no field to fill, so `rebind` only mirrors.
  const gone = new ObjectNotFound("py/b2", Cell);
  const mirror = await gone.rebind();
  assert.equal(mirror.voltage, 5.5);

  await close(mirror);
});

test("a link to the type itself crosses in both directions", async () => {
  const outer = await Twin.own("./t1", { label: "outer" });
  const inner = await Twin.own("./t2", { label: "inner" });
  await ask({ op: "mirror", type: "Twin", name: "pt1", topic: "ts/t1" });
  await ask({ op: "alive", name: "pt1", alive: true }, "alive");

  (outer as any).other = inner;
  assert.ok(followed("ts/t2")(await readBack("pt1", "other", followed("ts/t2"))));

  // Python writes a self-link; the TypeScript mirror follows it and reads the target's fields.
  await ask({ op: "own", type: "Twin", name: "t3", topic: "t3", values: { label: "third" } });
  await ask({ op: "own", type: "Twin", name: "t4", topic: "t4", values: { label: "fourth" } });
  await ask({ op: "set", name: "t3", field: "other", value: { link: "py/t4" } });
  const mirror = await Twin.mirror("py/t3");
  assert.equal((mirror as any).label, "third");
  await until(() => (mirror as any).other?.label === "fourth", 8000);

  await close(outer, inner, mirror);
});
