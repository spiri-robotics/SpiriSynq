#!/usr/bin/env python3
"""Check a release tag against both package versions, and print what npm needs.

Python and TypeScript ship one SpiriSynq at one version. The two spellings differ for pre-releases:
`pyproject.toml` writes `1.0.0rc1` (PEP 440, what PyPI wants) and `ts/package.json` writes
`1.0.0-rc.1` (semver, what npm wants). This script checks a tag against both spellings and prints
the version, its semver form and the dist-tag to publish under. Pre-releases go to `next`, so
`npm install spirisynq` keeps giving the latest stable release, as pip's default does.

The publish workflow evaluates it:

    eval "$(python3 scripts/check_ts_version.py v1.0.0rc1)"

which sets `version`, `npm_version` and `dist_tag`. Exit is non-zero when a version disagrees, with
the mismatch named. A PEP 440 version npm can't express (`1.0.0.dev1`, `1.0.0.post1`) is refused
the same way, not published under a mangled name.
"""

from __future__ import annotations

import argparse
import json
import re
import tomllib
from pathlib import Path

# PEP 440's final release and its three pre-release spellings; `c` and `pre` are aliases for rc.
_RELEASE = re.compile(
    r"^(?P<release>\d+\.\d+\.\d+)(?:(?P<pre>rc|a|b|alpha|beta|c|pre)(?P<n>\d+))?$"
)

# PEP 440's pre-release spellings mapped to semver identifiers, as npm reads them.
_PRE = {"a": "a", "alpha": "a", "b": "b", "beta": "b", "c": "rc", "pre": "rc", "rc": "rc"}


def semver(version: str) -> str:
    """The version as npm writes it. `1.0.0rc1` becomes `1.0.0-rc.1`.

    Raises ValueError for a version npm has no form for, rather than inventing one.
    """
    match = _RELEASE.match(version)
    if not match:
        raise ValueError(
            f"{version!r}: npm needs X.Y.Z, optionally with rc/a/b and a number (1.0.0rc1). "
            "A dev, post or local version has no semver form."
        )
    release = match["release"]
    if not match["pre"]:
        return release
    name = _PRE[match["pre"]]
    return f"{release}-{name}.{match['n']}"


def dist_tag(version: str) -> str:
    """`next` for a pre-release, `latest` otherwise."""
    return "next" if "-" in semver(version) else "latest"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("tag", help="the git tag being released, such as v1.0.0rc1")
    args = parser.parse_args()

    root = Path(__file__).resolve().parent.parent
    pyproject = tomllib.loads((root / "pyproject.toml").read_text())["project"]["version"]
    package = json.loads((root / "ts" / "package.json").read_text())["version"]
    tag = args.tag.removeprefix("v")

    problems = []
    if f"v{tag}" != args.tag:
        problems.append(f"{args.tag!r} is not a tag of the form vX.Y.Z...")
    if tag != pyproject:
        problems.append(f"the tag says {tag}, pyproject.toml says {pyproject}")
    try:
        npm = semver(pyproject)
    except ValueError as error:
        problems.append(str(error))
    else:
        if package != npm:
            problems.append(
                f"ts/package.json says {package}, pyproject.toml's {pyproject} writes {npm} here"
            )
    if problems:
        for problem in problems:
            print(f"::error::{problem}")
        return 1

    print(f"version={pyproject}")
    print(f"npm_version={npm}")
    print(f"dist_tag={dist_tag(pyproject)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
