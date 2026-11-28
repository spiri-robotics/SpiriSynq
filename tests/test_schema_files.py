"""Schema files: `synq schema export` and the functions under it."""

import json
import textwrap
import uuid

import pytest

from SpiriSynq.schema import declared_types, get_schema, read_schema_text, schema_text

from .test_cli import documents, invoke

ROVER = """
    from dataclasses import dataclass

    from SpiriSynq.syncable_objects import SyncableObject


    @dataclass
    class Rover(SyncableObject):
        synq_type_id = "{uuid}:1"
        speed: float = 1.0
"""


@pytest.fixture
def package(tmp_path, monkeypatch):
    """Writes a package of its own name from `{path: source}`, importable from `tmp_path`."""
    monkeypatch.syspath_prepend(str(tmp_path))
    monkeypatch.chdir(tmp_path)

    def write(files: dict[str, str]) -> str:
        name = f"pkg_{uuid.uuid4().hex[:8]}"
        for path, source in {"__init__.py": "", **files}.items():
            target = tmp_path / name / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(textwrap.dedent(source).format(uuid=uuid.uuid4(), pkg=name))
        return name

    return write


def test_only_types_declared_in_the_code_are_found(package):
    name = package(
        {
            "__init__.py": "from .rover import Rover\n",
            "rover.py": ROVER,
            "sub/__init__.py": "",
            "sub/beacon.py": ROVER.replace("Rover", "Beacon"),
            "built.py": """
                from SpiriSynq.schema import class_from_schema, get_schema
                from {pkg}.rover import Rover

                Built = class_from_schema(get_schema(Rover))
            """,
        }
    )
    found = sorted(f"{c.__module__}.{c.__name__}" for c in declared_types(name))
    # Not Rover again as the package imports it, nor the class built from its schema.
    assert found == [f"{name}.rover.Rover", f"{name}.sub.beacon.Beacon"]
    assert [c.__name__ for c in declared_types(f"{name}.rover")] == ["Rover"]


def test_export_writes_a_file_per_type_and_checks_them(package, tmp_path):
    name = package({"rover.py": ROVER, "beacon.py": ROVER.replace("Rover", "Beacon")})
    out = tmp_path / "schemas"
    code, stdout, err = invoke("schema", "export", name, "--out", str(out))
    assert code == 0 and "2 written, 0 already current" in err
    written = {d["file"]: d["type"] for d in documents(stdout)}
    assert set(written) == {str(out / "Rover.schema.json"), str(out / "Beacon.schema.json")}
    rover = json.loads((out / "Rover.schema.json").read_text())
    assert rover["$id"] == written[str(out / "Rover.schema.json")]
    assert rover["properties"]["speed"] == {"type": "number", "default": 1.0}

    code, stdout, err = invoke("schema", "export", name, "--out", str(out))
    assert code == 0 and not stdout and "0 written, 2 already current" in err
    code, stdout, err = invoke("schema", "export", name, "--out", str(out), "--check")
    assert code == 0 and not stdout and "All 2 schema files are current" in err

    (out / "Rover.schema.json").write_text("{}")
    (out / "Beacon.schema.json").unlink()
    code, stdout, err = invoke("schema", "export", name, "--out", str(out), "--check")
    assert code == 1 and "2 of 2 schema files differ from the code" in err
    states = {d["file"].rsplit("/", 1)[1]: d["state"] for d in documents(stdout)}
    assert states == {"Rover.schema.json": "differs", "Beacon.schema.json": "missing"}
    assert (out / "Rover.schema.json").read_text() == "{}"  # --check wrote nothing


def test_export_refuses_what_it_cant_write(package, tmp_path):
    out = str(tmp_path / "schemas")
    twins = package({"a.py": ROVER, "b.py": ROVER})
    code, stdout, err = invoke("schema", "export", twins, "--out", out)
    assert code == 1 and not stdout and "two types would write Rover.schema.json" in err
    anonymous = package({"rover.py": ROVER.replace('synq_type_id = "{uuid}:1"', "")})
    code, _, err = invoke("schema", "export", anonymous, "--out", out)
    assert code == 1 and "has no type identity" in err
    code, _, err = invoke("schema", "export", "no_such_module_here", "--out", out)
    assert code == 1 and "can't import no_such_module_here" in err
    empty = package({})
    code, stdout, err = invoke("schema", "export", empty, "--out", out)
    assert code == 0 and not stdout and "No syncable types are declared" in err


def test_schema_text_is_stable_and_carries_bytes():
    from dataclasses import dataclass

    from SpiriSynq.syncable_objects import SyncableObject

    @dataclass
    class Probe(SyncableObject):
        synq_type_id = "1a2b3c4d-0000-4000-8000-000000000074:1"
        label: str = "é"

    text = schema_text(get_schema(Probe))
    assert text == schema_text(get_schema(Probe)) and text.endswith("}\n") and "é" in text
    schema = {"$id": "x", "x-wasm": {"m": {"loader": "wasm", "source": b"\x00asm"}}}
    back = read_schema_text(schema_text(schema))
    assert back["x-wasm"]["m"]["source"] == b"\x00asm"
    assert json.loads(schema_text(schema))["x-wasm"]["m"]["source"] == "AGFzbQ=="
    with pytest.raises(TypeError, match="a set in a schema has no JSON form"):
        schema_text({"bad": {1}})


def test_export_imports_from_the_working_directory(tmp_path, monkeypatch):
    import sys

    name = f"pkg_{uuid.uuid4().hex[:8]}"
    (tmp_path / name).mkdir()
    (tmp_path / name / "__init__.py").write_text(textwrap.dedent(ROVER).format(uuid=uuid.uuid4()))
    monkeypatch.setattr(sys, "path", [p for p in sys.path if p not in ("", str(tmp_path))])
    monkeypatch.chdir(tmp_path)
    code, stdout, _ = invoke("schema", "export", name, "--out", "schemas")
    assert code == 0 and [d["file"] for d in documents(stdout)] == ["schemas/Rover.schema.json"]
