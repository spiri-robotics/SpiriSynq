#!/bin/sh
# Builds the Rust core for the browser (rust/spirisynq-web, wasm32) and its JavaScript glue into
# ts/pkg. Run in `nix develop .#rust`, which has the wasm32 target, lld and wasm-bindgen-cli.
set -e
here=$(cd "$(dirname "$0")" && pwd)
target=${CARGO_TARGET_DIR:-$here/../rust/target}
(cd "$here/../rust" && cargo build --locked -p spirisynq-web --target wasm32-unknown-unknown --profile wasm)
rm -rf "$here/pkg"
wasm-bindgen --target web --out-dir "$here/pkg" "$target/wasm32-unknown-unknown/wasm/spirisynq_web.wasm"
# `wasm-opt` shrinks the module and drops the name sections: it's in the flake's rust shell, and
# skipped when it isn't installed. Size-optimizing the Rust profile alone leaves ~1.25 MB.
if command -v wasm-opt >/dev/null; then
  wasm-opt -Oz -o "$here/pkg/spirisynq_web_bg.tmp.wasm" "$here/pkg/spirisynq_web_bg.wasm"
  mv "$here/pkg/spirisynq_web_bg.tmp.wasm" "$here/pkg/spirisynq_web_bg.wasm"
fi
