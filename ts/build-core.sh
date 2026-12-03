#!/bin/sh
# Builds the Rust core for the browser (rust/spirisynq-web, wasm32) and its JavaScript glue into
# ts/pkg. Run in `nix develop .#rust`, which has the wasm32 target, lld and wasm-bindgen-cli.
set -e
here=$(cd "$(dirname "$0")" && pwd)
target=${CARGO_TARGET_DIR:-$here/../rust/target}
(cd "$here/../rust" && cargo build --locked -p spirisynq-web --target wasm32-unknown-unknown --release)
rm -rf "$here/pkg"
wasm-bindgen --target web --out-dir "$here/pkg" "$target/wasm32-unknown-unknown/release/spirisynq_web.wasm"
