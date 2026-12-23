# The container mutation testing runs in: `make mutants`, locally and in CI. Mutated code can do
# anything code can, so it runs here rather than on the host: with no network, the checkout
# mounted read-only, and a work volume that's thrown away (see the `mutants` target in the
# Makefile). The image holds only the toolchain; the script it runs, run.sh, comes from the
# checkout it tests.
#
# The Rust the `Rust` workflow tests with.
FROM rust:1.99.1

RUN cargo install --locked cargo-mutants@27.1.0

# Writable by whichever user `docker run --user` picks: Cargo's home (a named volume holding the
# dependency cache), the work volume, and the output directory. A volume starts with its
# directory's permissions. cargo, rustup's proxies and cargo-mutants stay in /usr/local/cargo/bin.
RUN mkdir -p -m 1777 /cargo /work /out
ENV CARGO_HOME=/cargo

ENTRYPOINT ["sh", "/src/rust/mutants/run.sh"]
