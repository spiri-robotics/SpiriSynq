// Remote methods that carry their own bytes: `.remoteRaw`, a caller's `beforeCall`, and an
// `afterCall` that reads each reply as a sample. Both directions run against Python, whose copy of
// the type is `Camera` in `ts/test/peers/peer.py`, with the same two methods written in Python.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { Reply, synq, t } from "../src/index.js";
import { network, python, until, type Net, type Proc } from "./net.js";

const ID = "3f0a1b2c-4d5e-4f60-9a7b-8c9d0e1f2a3b:1";

/** What the Python owner reports about the query it was given. */
type Seen = {
  key: string;
  parameters: Record<string, string>;
  payload: string;
  encoding: string;
  attachment: string;
  which?: string;
  quality?: number;
  path?: string;
};

const Camera = synq
  .type("Camera", { id: ID })
  .fields({ taken_at: t.float() })
  .remoteRaw("snapshot", {
    params: { which: t.str().default("front"), quality: t.int().default(90) },
    key: "shot/{which}",
    async *afterCall(self, replies) {
      const got: Reply[] = [];
      for await (const r of replies) got.push(r);
      const [image, header] = got;
      yield {
        jpeg: [...(image.payload ?? [])],
        encoding: image.encoding,
        attachment: Buffer.from(image.attachment ?? new Uint8Array()).toString(),
        seen: header.decode() as Seen,
      };
    },
  })
  .remoteRaw("write", {
    params: { path: t.str(), offset: t.int().default(0), data: t.str() },
    key: "write/data/{path}",
    async beforeCall(self, call, { path, offset, data }) {
      await call.send({
        payload: Buffer.from(data),
        parameters: { offset: String(offset) },
        encoding: "application/zlib",
        attachment: Buffer.from(`off=${offset}`),
      });
    },
  })
  .remote("flash", {
    params: { times: t.int().default(1) },
    returns: t.int(),
    async beforeCall(self, call, { times }) {
      await call.sendArgs({ times: times * 2 });
    },
  });

/** A page that owns the raw method instead of calling it: it answers with bytes of its own. */
const Shooter = synq
  .type("Camera", { id: ID })
  .fields({ taken_at: t.float() })
  .remoteRaw("snapshot", {
    params: { which: t.str().default("front"), quality: t.int().default(90) },
    key: "shot/{which}",
    async *run(self, query, { which, quality }) {
      const seen = {
        key: query.key,
        parameters: Object.fromEntries(query.parameters),
        payload: query.payload === null ? "" : Buffer.from(query.payload).toString(),
        encoding: query.encoding,
        attachment: query.attachment === null ? "" : Buffer.from(query.attachment).toString(),
        which,
        quality,
      };
      yield new Reply(Buffer.from(JSON.stringify(seen)), { encoding: "application/json" });
    },
  });

let net: Net;
let peer: Proc;

async function ask(op: object, answer = "done"): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect(answer);
}

/** Ask the peer something it fails at, and take the words it failed with. */
async function askError(op: object): Promise<any> {
  peer.send(JSON.stringify(op));
  return peer.expect("error");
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

test("a raw remote method answers with samples, and afterCall reads them", async () => {
  await ask({ op: "own", type: "Camera", name: "pc", topic: "camera" });
  const mirror = await Camera.mirror("py/camera");

  const got = await (mirror as any).snapshot({ which: "rear" });
  assert.deepEqual(got.jpeg, [0xff, 0xd8, 0x6a, 0x70, 0x65, 0x67, 0xff, 0xd9], "the bytes, as they came");
  assert.equal(got.encoding, "image/jpeg", "an encoding of the owner's own, kept as it was");
  assert.equal(got.attachment, "first", "and its attachment");

  const seen = got.seen as Seen;
  assert.equal(seen.which, "rear", "the key placeholder arrived as an argument");
  assert.match(seen.key, /\/@shot\/rear$/, "the key on the wire carries the method's mark");
  assert.equal(seen.quality, 90, "an argument nobody sent takes its default at the owner");
  assert.equal(seen.encoding, "application/yaml", "a call with no beforeCall carries YAML arguments");

  await close(mirror);
});

test("a beforeCall sends the call as its own sample, and the owner reads it", async () => {
  const mirror = (await Camera.mirror("py/camera")) as any;

  const got = await mirror.write({ path: "logs/today.txt", offset: 40, data: "chunk" });
  assert.equal(got.path, "logs/today.txt", "the key placeholder is the argument that fills it");
  assert.equal(got.payload, "chunk", "the bytes the caller sent, not encoded arguments");
  assert.equal(got.encoding, "application/zlib", "with the encoding the caller chose");
  assert.equal(got.attachment, "off=40", "and its attachment");
  assert.deepEqual(got.parameters, { offset: "40" }, "zenoh's selector parameters crossed too");

  await close(mirror);
});

test("a beforeCall writes the arguments of an ordinary call too", async () => {
  const mirror = (await Camera.mirror("py/camera")) as any;

  assert.equal(await mirror.flash({ times: 2 }), 4, "the hook doubled what went out");
  await until(() => mirror.taken_at === 4, 10_000);
  assert.equal(await mirror.flash({}), 6, "an argument nobody sent takes its default before the hook");

  await close(mirror);
});

test("Python calls a raw method the page owns, and reads the bytes back", async () => {
  const owner = await Shooter.own("./shooter", { taken_at: 1 });
  await ask({ op: "mirror", type: "Camera", name: "pm", topic: "ts/shooter" });
  await ask({ op: "alive", name: "pm", alive: true }, "alive");

  const result = await ask({ op: "call", name: "pm", method: "snapshot", args: { which: "rear", quality: 55 } }, "result");
  const seen = JSON.parse(Buffer.from(result.bytes, "base64").toString()) as Seen;
  assert.equal(seen.which, "rear", "the page read the argument out of the key");
  assert.equal(seen.quality, 55, "and the rest from the sample the call carried");
  assert.match(seen.key, /\/@shot\/rear$/);

  await close(owner);
});

test("a beforeCall that sends nothing, or twice, is refused", async () => {
  const Silent = synq
    .type("Camera", { id: ID })
    .fields({ taken_at: t.float() })
    .remoteRaw("snapshot", {
      params: { which: t.str().default("front") },
      key: "shot/{which}",
      async beforeCall() {},
    });
  const Twice = synq
    .type("Camera", { id: ID })
    .fields({ taken_at: t.float() })
    .remoteRaw("snapshot", {
      params: { which: t.str().default("front") },
      key: "shot/{which}",
      async beforeCall(self, call) {
        await call.sendArgs({ which: "a" });
        await call.send({ payload: Buffer.from("again") });
      },
    });

  const mirror = (await Silent.mirror("py/camera")) as any;
  await assert.rejects(() => mirror.snapshot({ which: "front" }), /snapshot's beforeCall returned without sending/);
  const twice = (await Twice.mirror("py/camera")) as any;
  await assert.rejects(() => twice.snapshot({ which: "front" }), /a beforeCall sends its call once/);

  await close(mirror, twice);
});

test("an owner that yields something besides a Reply fails the call", async () => {
  const Wrong = synq
    .type("Camera", { id: ID })
    .fields({ taken_at: t.float() })
    .remoteRaw("snapshot", {
      params: { which: t.str().default("front") },
      key: "shot/{which}",
      // Not a Reply: the answer is refused before anything goes out.
      async *run() {
        yield "just text" as unknown as Reply;
      },
    });
  const owner = await Wrong.own("./wrong", { taken_at: 1 });
  await ask({ op: "mirror", type: "Camera", name: "pw", topic: "ts/wrong" });
  await ask({ op: "alive", name: "pw", alive: true }, "alive");

  const result = await askError({ op: "call", name: "pw", method: "snapshot", args: {} });
  assert.match(String(result.message), /yields `Reply` objects/);

  await close(owner);
});

test("an owner that calls its own ordinary method gets no query", async () => {
  const Local = synq
    .type("Local", { id: "9c2d4e6f-8a0b-4c1d-9e3f-5b7d9c1e0a24:1" })
    .fields({ kept: t.int() })
    .remote("twice", {
      params: { n: t.int() },
      returns: t.int(),
      run(self, { n }, query) {
        return n + (query === null ? 1 : 0);
      },
    });
  const owner = await Local.own("./local", { kept: 1 });

  assert.equal(await (owner as any).twice({ n: 3 }), 4, "its own code answers, with no query to read");

  await close(owner);
});

test("an owner can't call its own raw method", async () => {
  const owner = (await Shooter.own("./own-call", { taken_at: 1 })) as any;
  assert.throws(() => owner.snapshot({ which: "front" }), /raw remote method: only a query can call it/);
  await close(owner);
});

test("a Reply written the usual way reads back, and one in another encoding doesn't", async () => {
  const value = { taken_at: 1.5, note: "one frame" };
  const encoded = Reply.encode(value);
  assert.equal(encoded.encoding, "application/yaml", "encode writes the usual way");
  assert.deepEqual(encoded.decode(), value, "and decode reads it back");

  const bytes = new Reply(new Uint8Array([0xff, 0xd8]), { encoding: "image/jpeg" });
  assert.throws(() => bytes.decode(), /isn't written the usual way/);
  assert.deepEqual([...bytes.payload], [0xff, 0xd8], "its own encoding says no value is inside");
});

test("an afterCall that fails, or answers twice for one value, says so", async () => {
  const Mirror = synq
    .type("Camera", { id: ID })
    .fields({ taken_at: t.float() })
    .remoteRaw("snapshot", {
      params: { which: t.str().default("front") },
      key: "shot/{which}",
      async *afterCall(self, replies) {
        for await (const r of replies) void r.payload;
        yield 1;
        yield 2;
      },
    });
  const mirror = (await Mirror.mirror("py/camera")) as any;
  await assert.rejects(() => mirror.snapshot({ which: "front" }), /expected one result, got 2/);

  // The peer's `snapshot` answers with two replies; nothing here reads them as values.
  const Plain = synq
    .type("Camera", { id: ID })
    .fields({ taken_at: t.float() })
    .remoteRaw("snapshot", {
      params: { which: t.str().default("front") },
      key: "shot/{which}",
      async beforeCall(self, call, args) {
        await call.sendArgs(args);
      },
    });
  const plain = (await Plain.mirror("py/camera")) as any;
  await assert.rejects(() => plain.snapshot({ which: "front" }), /expected one result, got 2/);

  await close(mirror, plain);
});
