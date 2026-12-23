// Loading the Rust core, compiled to WebAssembly (rust/spirisynq-web): the browser fetches it
// next to its glue; Node, for tests, reads it from the package.
import init, { initSync, Core } from "../pkg/spirisynq_web.js";

let loading: Promise<void> | null = null;

/** Load the core once. `wasm` overrides where its WebAssembly comes from. */
export function loadCore(wasm?: BufferSource | URL | string): Promise<void> {
  loading ??= (async () => {
    if (wasm !== undefined) {
      await init({ module_or_path: wasm });
    } else if (typeof process !== "undefined" && process.versions?.node !== undefined) {
      const { readFile } = await import("node:fs/promises");
      initSync({ module: await readFile(new URL("../pkg/spirisynq_web_bg.wasm", import.meta.url)) });
    } else {
      await init();
    }
  })();
  return loading;
}

export { Core };
