#!/bin/sh
# Mutation testing, inside the container rust/mutants/Dockerfile builds: `make mutants` runs it.
#
#   run.sh fetch          download the crates the workspace needs (the one step with a network)
#   run.sh run [ARGS...]  test the mutants of the crates below; ARGS go to cargo-mutants
#
# Fails when a mutant is missed: it changed what the code does and no test noticed. A missed
# mutant gets a test, or `#[mutants::skip]` with a comment saying why the change can't be seen.
set -eu

# Mutated code runs only in a container. rust/.cargo/mutants.toml makes the same check before
# every test binary, so `cargo mutants` run by hand on the host stops at its baseline.
if [ ! -e /.dockerenv ] && [ ! -e /run/.containerenv ]; then
    echo "run.sh: not in a container; run \`make mutants\`" >&2
    exit 97
fi

# The crates whose mutants must all be caught. Crates join when their missed mutants are dealt
# with: the core first, then outward to the bindings.
PACKAGES="-p spirisynq-yaml -p spirisynq-schema -p spirisynq-core"

cd /src/rust
case "${1:-}" in
fetch)
    exec cargo fetch --locked
    ;;
run)
    shift
    export CARGO_NET_OFFLINE=true TMPDIR=/work
    # Keep assertions and overflow checks, but avoid linking debug symbols for every mutant.
    export CARGO_PROFILE_TEST_DEBUG=0
    status=0
    # shellcheck disable=SC2086 # PACKAGES is a list of arguments
    cargo mutants $PACKAGES --output /out --jobs "${MUTANTS_JOBS:-2}" "$@" || status=$?
    missed=/out/mutants.out/missed.txt
    if [ -s "$missed" ]; then
        echo "Missed mutants:" >&2
        cat "$missed" >&2
        exit 1
    fi
    # 3: some mutants timed out and none were missed. A mutant that hangs the tests is caught.
    if [ "$status" -ne 0 ] && [ "$status" -ne 3 ]; then
        exit "$status"
    fi
    ;;
*)
    echo "usage: run.sh fetch | run [cargo-mutants arguments]" >&2
    exit 2
    ;;
esac
