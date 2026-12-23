#!/usr/bin/env python3
"""Check what an npm tarball carries: the files list, the entry points, the wasm core.

`npm pack` writes the tarball; this script reads it and checks that what `package.json` promises is
actually inside, so a missing build step fails here instead of reaching someone's `npm install`. The
publish workflow runs it on every tag and on every dry run.

    python3 scripts/check_npm_tarball.py /tmp/tarball/spirisynq-1.0.0.tgz

Exit is non-zero, with the problem named, when:
  - package.json isn't at the tarball's root, or doesn't parse;
  - a `main`/`types`/`exports` target names a path that isn't in the tarball;
  - `files` names something the tarball doesn't carry;
  - the wasm core (`dist/pkg/*.wasm`) is missing, which means `build-core.sh` didn't run;
  - a `.ts`, `node_modules` or `dist/test` path got packed that shouldn't be there.
"""

from __future__ import annotations

import argparse
import json
import tarfile
from pathlib import Path

# The core a page downloads, and the core with the schema generator that the command line runs. A
# missing one means ts/build-core.sh didn't run, or `files` left the directory out.
_WASM = ("dist/pkg/spirisynq_web_bg.wasm", "dist/pkg-gen/spirisynq_web_bg.wasm")

# Paths that would bloat the package or leak test and source-only material.
_NOT_WANTED = ("node_modules/", "dist/test/", ".tsbuildinfo", "/tests/")


def targets(package: dict) -> list[str]:
    """Every path package.json points at through main, types and exports."""
    # `bin` names the command line: npm runs it, so it has to be in the tarball.
    bin_ = package.get("bin")
    if isinstance(bin_, str):
        bin_ = {"spirisynq": bin_}
    found = [package.get("main"), package.get("types"), *(bin_ or {}).values()]
    exports = package.get("exports")

    def walk(node: object) -> None:
        if isinstance(node, str):
            found.append(node)
        elif isinstance(node, dict):
            for value in node.values():
                walk(value)

    walk(exports)
    return [target.removeprefix("./") for target in found if isinstance(target, str)]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("tarball", help="the .tgz npm pack wrote")
    args = parser.parse_args()

    problems: list[str] = []
    with tarfile.open(args.tarball) as archive:
        members = [member for member in archive.getmembers() if member.isfile()]
        names = sorted(member.name.split("/", 1)[1] for member in members)
        modes = {member.name.split("/", 1)[1]: member.mode for member in members}
        root = next(
            (member for member in archive.getmembers() if member.name.endswith("package.json")),
            None,
        )
        if root is None:
            print("::error::no package.json at the tarball's root")
            return 1
        raw = archive.extractfile(root).read()

    try:
        package = json.loads(raw)
    except json.JSONDecodeError as error:
        print(f"::error::the tarball's package.json doesn't parse: {error}")
        return 1

    for target in targets(package):
        if target not in names:
            problems.append(f"package.json points at {target}, which isn't in the tarball")
    for entry in package.get("files", []):
        prefix = entry.removeprefix("./").rstrip("/")
        if not any(name == prefix or name.startswith(prefix + "/") for name in names):
            problems.append(f"files lists {entry}, which carries nothing")
    for wasm in _WASM:
        if wasm not in names:
            problems.append(
                f"{wasm} is missing: ts/build-core.sh didn't run, so nothing would be downloaded "
                "or generated"
            )
    # npm runs `bin` through the shell, so the launcher has to keep its executable bit.
    bin_ = package.get("bin")
    bin_paths = [bin_] if isinstance(bin_, str) else list((bin_ or {}).values())
    for path in bin_paths:
        name = path.removeprefix("./")
        if name in modes and not modes[name] & 0o111:
            problems.append(f"{name} is the command line but isn't executable")
    for name in names:
        for unwanted in _NOT_WANTED:
            if unwanted in name:
                problems.append(f"{name} shouldn't be published")

    print(f"{len(names)} files in {Path(args.tarball).name}:")
    for name in names:
        print(f"  {name}")
    for problem in problems:
        print(f"::error::{problem}")
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
