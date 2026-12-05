"""What a built wheel has to pass on its own: import the engine, run the CLI, sync an object.

This runs against an installed wheel in a clean environment, not against the checkout: no test
suite, no dev dependencies, and no source tree. It checks the three things a wheel can get wrong
on one platform while still looking fine on another — the Rust extension module, the console
scripts, and Zenoh's own networking, here over loopback TCP with multicast scouting off (as the
test suite uses). Run it with the wheel installed:

    python scripts/smoke_wheel.py

It prints one line per check and exits non-zero, naming what failed.
"""

import os
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass, field
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path
from typing import Any

OWNER_TOPIC = "smoke-owner"
MIRROR_TOPIC = "smoke-mirror"
# The type names itself: the smoke test's types aren't in a PyPI package.
TYPE_ID = "9a7c4f0e-2d51-4b83-a6f0-5e1b7c83d9a4:1"


def check_import() -> None:
    """The wheel's Rust engine imports, and the package's metadata is there."""
    from SpiriSynq import _core, qos
    from SpiriSynq.syncable_objects import SyncableObject

    if not hasattr(_core, "Node"):
        raise SystemExit(f"the extension module has no Node: {_core.__file__}")
    if not hasattr(SyncableObject, "synq_absolute_path") or not qos.reliable:
        raise SystemExit("the package's own API is incomplete")
    try:
        dist = version("spirisynq")
    except PackageNotFoundError as e:
        raise SystemExit(f"the installed distribution has no metadata: {e}") from None
    print(f"imported SpiriSynq {dist} from the wheel, engine at {_core.__file__}")


def check_cli() -> None:
    """The console script runs and prints its usage."""
    # A wheel puts its scripts beside the interpreter it installed for. An unactivated venv keeps
    # that directory off PATH, so look there first, then in PATH.
    beside = Path(sys.executable).parent / ("synq.exe" if os.name == "nt" else "synq")
    script = str(beside) if beside.exists() else shutil.which("synq")
    if script is None:
        raise SystemExit(
            "no `synq` beside the interpreter or on PATH: the wheel's entry points didn't install"
        )
    got = subprocess.run([script, "--help"], capture_output=True, text=True, timeout=60)
    if got.returncode != 0 or "Usage" not in got.stdout:
        raise SystemExit(f"`synq --help` failed ({got.returncode}): {got.stdout} {got.stderr}")
    print("`synq --help` printed usage")


def config(**transport: Any) -> dict:
    """A Zenoh config on loopback TCP, with multicast scouting off."""
    return {"scouting": {"multicast": {"enabled": False}}, **transport}


def wait_for(predicate, timeout: float = 20.0, why: str = "") -> None:
    """Poll `predicate` until it's true; give up and say so after `timeout` seconds."""
    deadline = time.monotonic() + timeout
    while not predicate():
        if time.monotonic() > deadline:
            raise SystemExit(f"timed out after {timeout}s: {why}")
        time.sleep(0.02)


def check_round_trip() -> None:
    """An owner and a mirror in two sessions sync over loopback TCP."""
    from SpiriSynq.remote_callables import remote_method
    from SpiriSynq.session import Session, current_session
    from SpiriSynq.syncable_objects import SyncableObject

    @dataclass
    class Battery(SyncableObject):  # noqa: N801 - the type names itself as its topic's last part
        """One owner-side method, so a call crosses the wire too."""

        synq_type_id = TYPE_ID
        voltage: float = 0.0
        labels: list[str] = field(default_factory=list)

        @remote_method
        def charge(self, percent: int) -> int:
            self.voltage = float(percent) / 10
            return percent

    # The owner listens on a random local port; the mirror connects to it.
    listen = config(listen={"endpoints": ["tcp/127.0.0.1:0"]})
    owner = Session(base_topic=OWNER_TOPIC, config=listen)
    endpoint = owner.node.locators()[0]
    mirror = Session(base_topic=MIRROR_TOPIC, config=config(connect={"endpoints": [endpoint]}))
    try:
        wait_for(lambda: mirror.node.peers(), why="the two sessions never became peers")

        # An object joins the session that's the default when it's made, so make it the default
        # here rather than let the object land in a session of its own.
        token = current_session.set(owner)
        try:
            held = Battery("pack", synq_authoritive=True, voltage=12.5, labels=["a"])
        finally:
            current_session.reset(token)

        seen = Battery.from_topic(held.synq_absolute_path, session=mirror)
        wait_for(lambda: seen.voltage == 12.5, why=f"the mirror read {seen.voltage}, not 12.5")
        wait_for(lambda: seen.labels == ["a"], why=f"the mirror read {seen.labels}")

        held.voltage = 7.0
        wait_for(lambda: seen.voltage == 7.0, why=f"the mirror kept {seen.voltage} after a write")

        got = seen.charge(35)
        if got != 35 or held.voltage != 3.5:
            raise SystemExit(f"the remote method answered {got}, owner's voltage is {held.voltage}")
        wait_for(lambda: seen.voltage == 3.5, why="the mirror never took the method's write")
        print(f"round trip over {endpoint}: mirror saw 12.5, then 7.0; charge(35) -> {got}")
    finally:
        mirror.close()
        owner.close()


def main() -> None:
    try:
        check_import()
        check_cli()
        check_round_trip()
    except ImportError as e:
        # A wheel whose engine module is missing or won't load fails here, where it can be named.
        raise SystemExit(f"the installed package doesn't import: {e}") from None
    print(f"wheel checks passed on {sys.version.split()[0]}")


if __name__ == "__main__":
    main()
