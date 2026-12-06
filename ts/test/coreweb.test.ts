// The page's own way of finding the core: no bytes given to the loader, and no Node to read a file.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

import { Core, loadCore } from "../src/core.js";

test("with nothing but a fetch, the core comes from beside its own glue", async () => {
  const wasm = await readFile(new URL("../pkg/spirisynq_web_bg.wasm", import.meta.url));
  // On Node the binding reads its WebAssembly out of the package. Hide that, and serve the bytes the
  // way a page does: fetched, from the URL next to the glue.
  const savedProcess = globalThis.process;
  const savedFetch = globalThis.fetch;
  try {
    (globalThis as any).process = { versions: {} };
    globalThis.fetch = (async () =>
      new Response(wasm, { headers: { "content-type": "application/wasm" } })) as typeof fetch;
    await loadCore();
    const zid = new Uint8Array(randomBytes(16));
    const core = new Core(zid, new Uint32Array(randomBytes(4).buffer)[0] & 0x0fffffff, performance.now());
    assert.equal(core.pollNotice(), undefined, "the fetched module gave us a working core");
  } finally {
    globalThis.fetch = savedFetch;
    (globalThis as any).process = savedProcess;
  }
});
