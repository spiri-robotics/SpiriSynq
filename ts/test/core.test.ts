// Loading the WebAssembly core from bytes given to it: what a page does after it fetches them.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

import { Core, loadCore } from "../src/core.js";

test("the core loads from bytes handed to it", async () => {
  const wasm = await readFile(new URL("../pkg/spirisynq_web_bg.wasm", import.meta.url));
  assert.ok(wasm.byteLength > 0, "the built core is there to load");
  await loadCore(wasm);
  // A core made from those bytes answers, which is all a page needs from the loader. A fresh one
  // has nothing to send and no deadline before it can act.
  const zid = new Uint8Array(randomBytes(16));
  const core = new Core(zid, new Uint32Array(randomBytes(4).buffer)[0] & 0x0fffffff, performance.now());
  assert.equal(core.pollNotice(), undefined);
  assert(core.nextDeadline() > 0, "the core set a deadline");
});
