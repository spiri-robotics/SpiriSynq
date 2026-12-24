# SpiriSynq tasks. Each mirrors a CI job, so `make check` passing locally
# means CI should too.

# Vale is not a Python package, so `uv` cannot install it: get it from nixpkgs
# (`nix-shell -p vale`) or your system package manager. When it is not on PATH,
# point at it: make VALE=/path/to/vale lint-docs
VALE ?= vale

.PHONY: help check perf lint format test docs docs-serve pdf lint-docs clean rust-lint rust-test mutants interpreters ts-prototype ts-build ts-test

help:
	@echo "make check       lint and test and build docs, as CI does"
	@echo "make lint        ruff format --check and ruff check"
	@echo "make format      apply ruff formatting and fixes"
	@echo "make test        run pytest"
	@echo "make perf        RPC latency samples, optional BASE_PYTHON=path/to/base/python"
	@echo "make rust-lint   cargo fmt --check and clippy, for the Rust core"
	@echo "make rust-test   Rust tests, failing below 100% line and function coverage"
	@echo "make mutants     mutation testing of the Rust core, in Docker (before every tag)"
	@echo "make interpreters rebuild the WASM interpreters spirisynq-extism bundles (needs Nix)"
	@echo "make ts-prototype type-check the TypeScript API's prototype (needs Nix)"
	@echo "make ts-build    build the browser core and the generator core into ts/ and install ts/'s npm packages (needs Nix)"
	@echo "make ts-test     build and test the TypeScript package against Python peers (needs Nix)"
	@echo "make docs        build HTML docs into docs/_build/html"
	@echo "make docs-serve  build docs and serve them on http://127.0.0.1:8000"
	@echo "make pdf         build the controlled PDF (needs LaTeX: latexmk, texlive with XeLaTeX, rsvg-convert)"
	@echo "make lint-docs   check the docs' prose with Vale"
	@echo "make clean       remove build output"

check: lint test docs rust-lint rust-test ts-build ts-test
lint:
	uv run ruff format --check .
	uv run ruff check .

format:
	uv run ruff format .
	uv run ruff check --fix .
	cd rust && cargo fmt

test:
	uv run pytest

perf:
	uv run --no-sync python scripts/bench_rpc.py $(if $(BASE_PYTHON),--base-python "$(BASE_PYTHON)") $(PERF_ARGS)

rust-lint:
	cd rust && cargo fmt --check
	cd rust && cargo clippy --locked --all-targets -- -D warnings

# Needs Rust 1.96 or newer, cargo-llvm-cov, and LLVM tools matching rustc's LLVM (`rustc -vV`):
# rustup's llvm-tools-preview, or the flake's shell, which has them all:
#   nix develop .#rust -c make rust-test
# The extension module is measured by its Python tests (tests/core), with an instrumented
# build installed for the run; a plain build is put back afterwards.
# Enable continuous LLVM counters in the extension for the child that deliberately aborts.
COVERAGE_COUNTERS := $(if $(filter Linux,$(shell uname -s)),-Cllvm-args=-runtime-counter-relocation)
rust-test:
	status=0; (cd rust && export LLVM_COV=$${LLVM_COV:-$$(command -v llvm-cov)} LLVM_PROFDATA=$${LLVM_PROFDATA:-$$(command -v llvm-profdata)} \
		&& { [ -n "$$LLVM_COV" ] || unset LLVM_COV; } && { [ -n "$$LLVM_PROFDATA" ] || unset LLVM_PROFDATA; } \
		&& eval "$$(cargo llvm-cov show-env --sh)" \
		&& cargo llvm-cov clean --workspace \
		&& cargo test --locked --workspace --exclude spirisynq-python \
		&& (cd .. && uvx maturin develop --uv --locked -q -- $(COVERAGE_COUNTERS) && uv run --no-sync pytest -q tests/core) \
		&& cargo llvm-cov report --lcov --output-path target/lcov.info \
		&& cargo llvm-cov report --json --output-path target/coverage.json \
		&& uv run --no-sync python coverage_gate.py target/lcov.info target/coverage.json) || status=$$?; \
	uvx maturin develop --uv --locked -q; exit $$status

# Mutation testing with cargo-mutants, in the Docker image rust/mutants/Dockerfile builds. CI runs it
# on every tag and publishes nothing until it passes. The mutated code runs with no network, the
# checkout mounted read-only, a throwaway work volume, and no capabilities. The only volume that
# persists is the dependency cache. Results land in .mutants/mutants.out. cargo-mutants arguments
# go in MUTANTS_ARGS, e.g. MUTANTS_ARGS="--file spirisynq-core/src/keyexpr.rs" or "--shard 0/4".
MUTANTS_IMAGE ?= spirisynq-mutants
MUTANTS_JOBS ?= 2
MUTANTS_MEMORY ?= 12g
MUTANTS_ARGS ?=
MUTANTS_DOCKER = --rm --user $(shell id -u):$(shell id -g) -e HOME=/work --read-only --tmpfs /tmp \
	--cap-drop ALL --security-opt no-new-privileges --pids-limit 4096 -v "$(CURDIR)":/src:ro \
	-v spirisynq-mutants-cargo:/cargo -v /work

mutants:
	docker build -q -t $(MUTANTS_IMAGE) rust/mutants >/dev/null
	docker run $(MUTANTS_DOCKER) $(MUTANTS_IMAGE) fetch
	rm -rf .mutants && mkdir .mutants
	docker run $(MUTANTS_DOCKER) --network none --memory $(MUTANTS_MEMORY) -e MUTANTS_JOBS=$(MUTANTS_JOBS) \
		-v "$(CURDIR)/.mutants":/out $(MUTANTS_IMAGE) run $(MUTANTS_ARGS)

docs:
	uv run --group docs sphinx-build -W --keep-going -b html docs docs/_build/html

docs-serve: docs
	uv run python -m http.server --bind 127.0.0.1 --directory docs/_build/html 8000

# Named by spiri_docs for the document number and revision, as CI publishes it.
pdf:
	uv run --group docs sphinx-build -W --keep-going -b latex docs docs/_build/latex
	$(MAKE) -C docs/_build/latex all-pdf
	@echo "docs/_build/latex/$$(uv run --group docs python -m spiri_docs name).pdf"

lint-docs:
	@command -v "$(VALE)" >/dev/null 2>&1 || { echo "Vale not found: install it (nix-shell -p vale) or run make VALE=/path/to/vale lint-docs"; exit 1; }
	@test -d styles/Microsoft || "$(VALE)" sync   # Packages = Microsoft in .vale.ini
	"$(VALE)" docs/


clean:
	rm -rf docs/_build dist .mutants .pytest_cache .ruff_cache .coverage htmlcov rust/target

# The interpreters spirisynq-extism bundles, built from pinned sources with pinned tools
# (rust/spirisynq-extism/interpreters/default.nix) and committed. The build is reproducible: CI
# rebuilds them and fails if they differ from the committed ones.
interpreters:
	out=$$(nix build .#interpreters --no-link --print-out-paths) \
		&& install -m 644 $$out/*.wasm rust/spirisynq-extism/interpreters/

# The TypeScript API's typing prototype (ts/prototype): the guide's examples against declared
# types, with `@ts-expect-error` lines that must not compile. TypeScript comes from nixpkgs.
# Also generates TypeScript modules from fleet.py's schemas, which generated.ts uses.
# The browser core (rust/spirisynq-web, wasm32) and the TypeScript package that drives it.
# Run in `nix develop .#rust`, which has the wasm32 target, lld, wasm-bindgen-cli, binaryen,
# node and typescript. `npm ci` runs only when the lock file changes, so local runs stay quick.
ts/node_modules/.stamp: ts/package.json ts/package-lock.json
	cd ts && npm ci && touch node_modules/.stamp

ts-build: ts/node_modules/.stamp
	cd ts && ./build-core.sh

# The tests drive Python peers and `synq zenoh serve`, so the project environment must be there:
# serve answers the browser side over a WebSocket and the peers over TCP. No test uses multicast.
ts-test: ts-build
	uv sync --locked
	cd ts && npm test

ts-prototype:
	cd ts/prototype && rm -rf schemas generated \
		&& uv run --no-sync synq schema export fleet --out schemas >/dev/null \
		&& uv run --no-sync synq schema generate --lang ts schemas/*.schema.json --out generated >/dev/null \
		&& nix shell nixpkgs#typescript -c tsc -p .
