"""The README's samples are the ones that work.

The Python sample runs here against the test network. The TypeScript sample is checked two ways: it
is byte-identical to `ts/examples/readme.ts`, which `tsc` compiles, and this test keeps it that way.
"""

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def sample(language: str) -> str:
    """The one fenced block of that language in README.md."""
    text = (ROOT / "README.md").read_text()
    blocks = re.findall(rf"^```{language}\n(.*?)^```$", text, re.MULTILINE | re.DOTALL)
    assert len(blocks) == 1, f"README should hold one {language} sample, found {len(blocks)}"
    return blocks[0]


def test_the_python_sample_runs(capsys):
    """The autouse `session` fixture is this test's network: the sample opens objects on it."""
    exec(sample("python"), {"__name__": "__readme_sample__"})  # noqa: S102
    printed = capsys.readouterr().out.splitlines()
    assert printed == ["1", "0"]


def test_the_typescript_sample_is_the_one_tsc_compiles():
    example = (ROOT / "ts" / "examples" / "readme.ts").read_text()
    assert sample("ts").strip() == example.strip()
