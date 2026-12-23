// A field whose own code sends and reads its sample: `beforeSend` and `afterReceive` in both
// directions against Python, and what the declarations refuse. An object's own field and a struct's
// field each get them, at any depth. The Python copy of the types is in `ts/test/peers/peer.py`,
// with the same hooks written in Python.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { qos, synq, t } from "../src/index.js";
import { network, python, until, type Net, type Proc } from "./net.js";

const ID = "5b7d9f31-8c2a-4e6b-9d0f-3a5c7e9b1d2f:1";

/** What a hook was given, so a test can check the sample as well as the value it made. */
type Seen = { field: string; encoding: string; payload: number[]; attachment?: string };
const seen: Seen[] = [];

function text(bytes?: Uint8Array): string {
  return bytes === undefined ? "" : Buffer.from(bytes).toString("utf8");
}

const Scene = synq
  .type("Scene", { id: ID })
  .fields({ image: t.bytes(), caption: t.str() })
  .hooks("image", {
    beforeSend(self, image, sample) {
      sample.send(image, { encoding: "image/jpeg", attachment: Buffer.from(`n=${image.length}`) });
    },
    afterReceive(self, sample) {
      seen.push({
        field: "image",
        encoding: sample.encoding,
        payload: [...sample.payload],
        attachment: text(sample.attachment),
      });
      return new Uint8Array(sample.payload);
    },
  })
  .hooks("caption", {
    beforeSend(self, caption, sample) {
      sample.sendValue(caption, { qos: qos.background, reliability: qos.reliable });
    },
    afterReceive(self, sample) {
      seen.push({ field: "caption", encoding: sample.encoding, payload: [...sample.payload] });
      return sample.decode() as string;
    },
  });

/** The same type with one hook only, and that one reading the sample the usual way. */
const Reader = synq
  .type("Scene", { id: ID })
  .fields({ image: t.bytes(), caption: t.str() })
  .hooks("caption", {
    afterReceive(self, sample) {
      seen.push({ field: "caption", encoding: sample.encoding, payload: [...sample.payload] });
      return sample.decode() as string;
    },
  });

// --- a struct's own field, hooked like any other -------------------------------------------------

const JPEG_ID = "8b4d2f60-1a3c-4e5b-9d7f-2c6a8e0b4d71:1";
const PHOTO_ID = "2b6d4f80-7c9e-4a13-85b7-6d0f2a4c8e93:1";

/** The guide's "Custom encoding" example: one field of the struct carries its own sample, and is
 * on demand as well, so only a mirror that asked for it by name hears the writes. */
const Jpeg = synq
  .struct("Jpeg", { id: JPEG_ID })
  .fields({ quality: t.int().default(80), data: t.bytes().onDemand() })
  .hooks("data", {
    beforeSend(self, data, sample) {
      // The attachment names a field of the struct itself: a struct's hook is given the struct.
      sample.send(data, { encoding: "image/jpeg", attachment: Buffer.from(`ts-q=${self.quality}`) });
    },
    afterReceive(self, sample) {
      seen.push({
        field: "jpeg/data",
        encoding: sample.encoding,
        payload: [...sample.payload],
        attachment: text(sample.attachment),
      });
      return new Uint8Array(sample.payload);
    },
  });

const Photo = synq.type("Photo", { id: PHOTO_ID }).fields({ jpeg: Jpeg });

let net: Net;
let peer: Proc;

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

/** Take one report of a sample a hook read, leaving the rest for later checks. */
function take(field: string): Seen | undefined {
  const at = seen.findIndex((s) => s.field === field);
  return at < 0 ? undefined : seen.splice(at, 1)[0];
}

/** Ask the peer what its Python hooks read, until one of them read a sample with bytes in it.
 * Writing another field of the struct sends this one again, so an early record can hold the
 * field's empty default: the test wants the sample the hook sent, not any sample. */
async function pyHooks(tries = 40): Promise<any> {
  for (let at = 0; at < tries; at++) {
    const got = await ask({ op: "hooks" }, "hooks");
    const withBytes = got.find((record: any) => record.payload?.bytes !== undefined && record.payload.bytes !== "");
    if (withBytes !== undefined) return withBytes;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error("no Python hook read a sample with bytes in it");
}

async function close(...objects: object[]) {
  for (const o of objects) await (o as any)[Symbol.asyncDispose]();
}

before(async () => {
  net = await network();
  peer = await python(net, "peer");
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

test("a hooked field publishes what its hook sends, and nothing else", async () => {
  const owner = await Scene.own("./scene", { image: new Uint8Array([9]), caption: "start" });
  const mirror = await Scene.mirror("ts/scene");
  // Let the mirror take the state it starts with before anything is written: a value fetched on
  // subscribe and a value published live reach a copy by different paths.
  await until(() => (mirror as any).image.length === 1 && (mirror as any).caption === "start", 10_000);

  seen.length = 0;
  (owner as any).image = new Uint8Array([1, 2, 3]);
  (owner as any).caption = "hello";
  await until(() => (mirror as any).image.length === 3 && (mirror as any).caption === "hello", 10_000);
  assert.deepEqual((mirror as any).image, new Uint8Array([1, 2, 3]));

  const image = take("image");
  assert.equal(image?.encoding, "image/jpeg", "the encoding the hook chose crossed as it was");
  assert.deepEqual(image?.payload, [1, 2, 3]);
  assert.equal(image?.attachment, "n=3", "the attachment travelled with the sample");

  const caption = take("caption");
  assert.equal(caption?.encoding, "application/yaml", "sendValue wrote the value the usual way");

  await close(owner, mirror);
});

test("Python sends a sample of its own, and TypeScript reads it", async () => {
  await ask({ op: "own", type: "Scene", name: "ps", topic: "scene" });
  const mirror = await Reader.mirror("py/scene");

  await ask({ op: "set", name: "ps", field: "caption", value: "from py" });
  await until(() => (mirror as any).caption === "from py", 10_000);
  const caption = take("caption");
  assert.equal(caption?.encoding, "application/yaml", "Python's send_value wrote the usual way");

  // A field with no hook here keeps its value. A sample in an encoding of its own is no value this
  // copy can read, so the session reports it instead of applying it.
  const bad: [string, string][] = [];
  (mirror as any).synq.onBadData((path: string, reason: string) => bad.push([path, reason]));
  await ask({ op: "set", name: "ps", field: "image", value: { bytes: Buffer.from([0xff, 0xd8]).toString("base64") } });
  await until(() => bad.length > 0, 10_000);
  assert.equal(bad[0][0], "image");
  assert.match(bad[0][1], /isn't YAML/);
  assert.deepEqual((mirror as any).image, new Uint8Array());

  await close(mirror);
});

test("TypeScript sends a sample of its own, and Python reads it", async () => {
  // The peer's copy comes from the schema this module declares: hooks are code, so no schema
  // carries them, and that copy reads `caption` as an ordinary value.
  const owner = await Scene.own("./scene2", { image: new Uint8Array([7]), caption: "start" });
  await ask({ op: "mirror", schema: JSON.parse(JSON.stringify(synq.schemaOf(Scene))), name: "pm", topic: "ts/scene2" });
  await ask({ op: "alive", name: "pm", alive: true }, "alive");

  (owner as any).caption = "from ts";
  let value = "";
  for (let i = 0; i < 40 && value !== "from ts"; i++) {
    value = (await ask({ op: "get", name: "pm", field: "caption" }, "value")) as string;
  }
  assert.equal(value, "from ts", "the value Python read from the sample TypeScript sent");

  await close(owner);
});

test("reading a sample the usual way refuses an encoding of its own", async () => {
  // The Python owner of `py/scene` from the test above sends `image` as `image/jpeg`, which no
  // usual-way reading turns into a value.
  const Decoder = synq
    .type("Scene", { id: ID })
    .fields({ image: t.bytes(), caption: t.str() })
    .hooks("image", {
      afterReceive(self, sample) {
        // Never returns: the decode is what this test is about.
        return sample.decode() as Uint8Array;
      },
    });
  const mirror = await Decoder.mirror("py/scene");
  const bad: [string, string][] = [];
  (mirror as any).synq.onBadData((path: string, reason: string) => bad.push([path, reason]));

  await ask({ op: "set", name: "ps", field: "image", value: { bytes: Buffer.from([0x89, 0x50]).toString("base64") } });
  await until(() => bad.length > 0, 10_000);
  assert.equal(bad[0][0], "image");
  assert.match(bad[0][1], /isn't written the usual way/);
  assert.deepEqual((mirror as any).image, new Uint8Array(), "a sample that failed to read changed nothing");

  await close(mirror);
});

test("a beforeSend isn't given a sample to read", async () => {
  const ReadBack = synq
    .type("ReadBack", { id: "4a5b6c7d-8e9f-4a0b-9c1d-2e3f4a5b6c7d:1" })
    .fields({ data: t.bytes() })
    .hooks("data", {
      beforeSend(self, data, sample) {
        assert.throws(() => sample.decode(), /only an afterReceive is given a sample to read/);
        sample.send(data);
      },
    });
  await ReadBack.own("./readback", { data: new Uint8Array([1]) });
});

test("a hook that sends nothing, or twice, is refused", async () => {
  const Silent = synq
    .type("Silent", { id: "0c1e2d3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f:1" })
    .fields({ data: t.bytes() })
    .hooks("data", { beforeSend() {} });
  await assert.rejects(Silent.own("./silent"), /data_beforeSend returned without sending/);

  const Twice = synq
    .type("Twice", { id: "1d2e3f40-5a6b-4c7d-9e8f-0b1c2d3e4f50:1" })
    .fields({ data: t.bytes() })
    .hooks("data", {
      beforeSend(self, data, sample) {
        sample.send(data);
        sample.send(data);
      },
    });
  await assert.rejects(Twice.own("./twice"), /only a beforeSend sends its sample, once/);
});

test("a hook belongs to a field, and only the two this version runs", async () => {
  const One = synq.type("One", { id: "2e3f4051-6a7b-4d8e-9f0a-1b2c3d4e5f60:1" }).fields({ data: t.bytes() });
  assert.throws(() => (One as any).hooks("missing", { beforeSend() {} }), /One has no field `missing`/);
  assert.throws(
    () => One.hooks("data", { beforeSent: () => {} } as never),
    /One\.data has no hook `beforeSent`: only `beforeSend` and `afterReceive`/,
  );
  // Code that isn't a JavaScript function is WebAssembly, which no hook runs in this version.
  assert.throws(() => One.hooks("data", { beforeSend: "not a function" } as never), /isn't in this version/);

  // A struct's field is refused the same way as an object's, and so is a frozen struct: its fields
  // travel as one value, so there is no key of their own for a hook to sit on.
  const Sub = synq.struct("Sub", { id: "3f405162-7a8b-4e9f-0a1b-2c3d4e5f6071:1" }).fields({ n: t.int() });
  assert.throws(() => (Sub as any).hooks("missing", { beforeSend() {} }), /Sub has no field `missing`/);
  assert.throws(
    () => Sub.hooks("n", { beforeSent: () => {} } as never),
    /Sub\.n has no hook `beforeSent`: only `beforeSend` and `afterReceive`/,
  );
  assert.throws(() => Sub.hooks("n", { beforeSend: "not a function" } as never), /isn't in this version/);
  assert.throws(() => Sub.frozen().hooks("n", { beforeSend() {} }), /Sub is frozen: its fields travel as one value/);
  assert.throws(
    () => Sub.hooks("n", { beforeSend() {} }).frozen(),
    /Sub has field hooks: freezing it would leave them with no field to hook/,
  );
});

test("a struct's field sends its own sample, and Python reads it", async () => {
  const owner = await Photo.own("./photo");
  await ask({ op: "mirror", type: "Photo", name: "pp", topic: "ts/photo" });
  await ask({ op: "alive", name: "pp", alive: true }, "alive");
  // The field is on demand: its owner publishes it only while someone asks for it by name.
  await ask({ op: "subscribe", name: "pp", field: "jpeg/data" });
  // Python has requested the subscription. Wait for the publisher to see it too.
  await until(() => (owner as any).synq.hasListeners("jpeg/data"));

  (owner as any).jpeg.quality = 90;
  (owner as any).jpeg.data = new Uint8Array([0xff, 0xd8, 3]);

  const got = await pyHooks();
  assert.equal(got.encoding, "image/jpeg", "the encoding the struct's hook chose crossed as it was");
  assert.equal(
    Buffer.from(got.payload.bytes, "base64").toString("hex"),
    Buffer.from([0xff, 0xd8, 3]).toString("hex"),
  );
  assert.equal(
    Buffer.from(got.attachment.bytes, "base64").toString(),
    "ts-q=90",
    "the hook was given its struct, and read this one's quality",
  );

  // What an earlier sample left in the field can answer first, so read until this sample is there.
  // Python's `after_receive` prefixes what it read, which says which copy's code made the value.
  const want = Buffer.concat([Buffer.from("py:"), Buffer.from([0xff, 0xd8, 3])]).toString("base64");
  let value: any = { bytes: "" };
  for (let at = 0; at < 40 && value.bytes !== want; at++) {
    value = await ask({ op: "getsub", name: "pp", field: "jpeg", sub: "data" }, "value");
    if (value.bytes === want) break;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.equal(value.bytes, want);

  await close(owner);
});

test("Python sends a struct field's sample, and TypeScript reads it", async () => {
  await ask({ op: "own", type: "Photo", name: "po", topic: "photo" });
  const mirror = await Photo.mirror("py/photo");
  const unsubscribe = await (mirror as any).synq.subscribe("jpeg/data");
  seen.length = 0;

  await ask({ op: "setsub", name: "po", field: "jpeg", sub: "data", value: { bytes: Buffer.from([7, 8]).toString("base64") } });
  await until(() => (mirror as any).jpeg.data.length === 2, 10_000);

  const got = take("jpeg/data");
  assert.equal(got?.encoding, "image/jpeg", "the encoding Python's hook chose crossed as it was");
  assert.deepEqual(got?.payload, [7, 8]);
  assert.equal(got?.attachment, "py-q=80", "Python's hook was given its struct too");

  unsubscribe();
  await close(mirror);
});

test("a nested sample no hook reads is reported at its path", async () => {
  // The same object, mirrored by a copy whose struct declares the field without hooks: the core
  // tries to read the `image/jpeg` sample itself, and says it can't instead of applying anything.
  const Bare = synq.struct("Jpeg", { id: JPEG_ID }).fields({ quality: t.int().default(80), data: t.bytes().onDemand() });
  const BarePhoto = synq.type("Photo", { id: PHOTO_ID }).fields({ jpeg: Bare });
  const mirror = await BarePhoto.mirror("py/photo");
  await (mirror as any).synq.subscribe("jpeg/data");

  const bad: [string, string][] = [];
  (mirror as any).synq.onBadData((path: string, reason: string) => bad.push([path, reason]));
  await ask({ op: "setsub", name: "po", field: "jpeg", sub: "data", value: { bytes: Buffer.from([9]).toString("base64") } });
  await until(() => bad.length > 0, 10_000);

  assert.equal(bad[0][0], "jpeg/data", "the nested path is named as it is on the wire, without its @");
  assert.deepEqual((mirror as any).jpeg.data, new Uint8Array(), "a sample that failed to read changed nothing");

  await close(mirror);
});

test("one struct's hooks run wherever it's used", async () => {
  // Two types, each holding the same struct under a different name: its hooks mark and read the
  // field in both, at `jpeg/data` and at `shot/data`.
  const Album = synq.type("Album", { id: "4c7e9a12-3b5d-4f7e-8a0c-5d7f9b1e3c64:1" }).fields({ jpeg: Jpeg, name: t.str() });
  const Card = synq
    .type("Card", { id: "5d8f0b23-4c6e-4a8f-9b1d-6e0a2c4f8d75:1" })
    .fields({ shot: Jpeg, label: t.str() });

  const albums = await Album.own("./album", { jpeg: { quality: 70, data: new Uint8Array(0) }, name: "a" });
  const cards = await Card.own("./card", { shot: { quality: 60, data: new Uint8Array(0) }, label: "c" });
  const albumMirror = await Album.mirror("ts/album");
  const cardMirror = await Card.mirror("ts/card");
  await (albumMirror as any).synq.subscribe("jpeg/data");
  await (cardMirror as any).synq.subscribe("shot/data");

  (albums as any).jpeg.data = new Uint8Array([1]);
  (cards as any).shot.data = new Uint8Array([2, 2]);
  await until(() => (albumMirror as any).jpeg.data.length === 1, 10_000);
  assert.deepEqual((albumMirror as any).jpeg.data, new Uint8Array([1]), "the hooks marked `jpeg/data` raw");
  await until(() => (cardMirror as any).shot.data.length === 2, 10_000);
  assert.deepEqual((cardMirror as any).shot.data, new Uint8Array([2, 2]), "and `shot/data` too");

  await close(albums, cards, albumMirror, cardMirror);
});
