"""`_core.generate_schemas`: the module writer behind `synq schema generate`."""

import json

import pytest

from SpiriSynq import _core

from .conftest import BATTERY

# `generate` names the generated type after the schema's `title`; BATTERY has none.
BATTERY_SCHEMA = {**BATTERY, "title": "Battery"}


def _inputs():
    return [("Battery.schema.json", json.dumps(BATTERY_SCHEMA), BATTERY_SCHEMA)]


def test_generate_writes_a_python_module_and_its_stub():
    files, warnings = _core.generate_schemas("python", _inputs())
    assert [(path, type_id) for path, type_id, _ in files] == [
        ("battery.py", "urn:pypi:spiri-robot:1.0:spirirobot.Battery"),
        ("battery.pyi", "urn:pypi:spiri-robot:1.0:spirirobot.Battery"),
    ]  # fmt: skip
    assert warnings == []
    contents = dict((path, text) for path, _, text in files)
    assert "Battery = class_from_schema(_BATTERY)" in contents["battery.py"]
    assert "@dataclass\nclass Battery(SyncableObject):" in contents["battery.pyi"]
    stub = contents["battery.pyi"]
    assert "def set_limit(self, *, percent: int = ...) -> int: ...\n" in stub


def test_generate_writes_a_typescript_module():
    files, warnings = _core.generate_schemas("ts", _inputs())
    assert [(path, type_id) for path, type_id, _ in files] == [
        ("Battery.ts", "urn:pypi:spiri-robot:1.0:spirirobot.Battery")
    ]
    assert warnings == []
    assert "export const schema = {" in files[0][2]
    assert "as const;" in files[0][2]


def test_generate_refuses_an_unknown_language():
    with pytest.raises(ValueError, match="cobol"):
        _core.generate_schemas("cobol", _inputs())
