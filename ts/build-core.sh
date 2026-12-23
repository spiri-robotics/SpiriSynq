#!/usr/bin/env bash
# Build the browser core: spirisynq-web for wasm32, through wasm-bindgen, into ts/pkg.
#
# Run it through `make ts-build` (nix develop .#rust -c make ts-build): it needs the wasm32 target,
# a linker that knows it, and wasm-bindgen. `cargo zigbuild` and home-manager's node2nix paths don't
# reach wasm; this is the supported path, and CI (.github/workflows/typescript.yml) runs the same
# commands. `wasm-opt` then shrinks the module: a page downloads it.
#
# The second build, into ts/pkg-gen, carries the schema generator (the crate's default `gen`
# feature), which the npm command line runs. A page gets pkg without it, so its download does not
# pay for a build-time tool.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
manifest="$here/../rust/Cargo.toml"

build() {
    local out=$1
    shift
    cargo build "$@" --manifest-path "$manifest" -p spirisynq-web \
        --target wasm32-unknown-unknown --profile wasm
    wasm-bindgen --target web --out-dir "$here/$out" \
        "$here/../rust/target/wasm32-unknown-unknown/wasm/spirisynq_web.wasm"
    if command -v wasm-opt >/dev/null 2>&1; then
        wasm-opt -Oz --enable-bulk-memory -o "$here/$out/spirisynq_web_bg.wasm" \
            "$here/$out/spirisynq_web_bg.wasm"
    else
        echo "warning: no wasm-opt: $out ships unoptimized, and is a few hundred KB bigger" >&2
    fi
}

cd "$(dirname "$manifest")"
build pkg --no-default-features
build pkg-gen

for f in pkg/spirisynq_web.js pkg-gen/spirisynq_web.js; do
    echo "==> $f: no top-level await (roll-up and tsc's module emit both refuse it)"
    if grep -n '^await ' "$here/$f" >/dev/null; then
        echo "error: wasm-bindgen emitted a top-level await in $f" >&2
        exit 1
    fi
done

core=$(du -h "$here/pkg/spirisynq_web_bg.wasm" | cut -f1)
gen=$(du -h "$here/pkg-gen/spirisynq_web_bg.wasm" | cut -f1)
echo "==> $core of core for the browser, $gen with the generator"
