// A field whose own code sends and reads its sample: `beforeSend` and `afterReceive` in both
// directions against Python, and what the declarations refuse. The Python copy of the type is
// `Scene` in `ts/test/peers/peer.py`, with the same hooks written in Python.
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

  // A struct's fields have none yet: the declaration says so rather than storing nothing.
  const Sub = synq.struct("Sub", { id: "3f405162-7a8b-4e9f-0a1b-2c3d4e5f6071:1" }).fields({ n: t.int() });
  assert.throws(() => Sub.hooks("n", { beforeSend() {} }), /isn't in this version/);
});
