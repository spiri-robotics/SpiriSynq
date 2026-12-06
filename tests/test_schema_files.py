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


LINKED = """
    from dataclasses import dataclass

    from SpiriSynq.remote_callables import remote_method
    from SpiriSynq.syncable_objects import SyncableObject


    @dataclass
    class Camera(SyncableObject):
        synq_type_id = "{uuid}:1"
        exposure: float = 0.01


    @dataclass
    class Rover(SyncableObject):
        synq_type_id = "{uuid}:2"
        speed: float = 1.5
        camera: Camera | None = None
        buddy: "Rover | None" = None

        @remote_method
        def set_limit(self, percent: int, hard: bool = False) -> int:
            return percent


    @dataclass
    class Dock(SyncableObject):
        synq_type_id = "{uuid}:3"
        docked: "Truck | None" = None


    @dataclass
    class Truck(SyncableObject):
        synq_type_id = "{uuid}:4"
        home: Dock | None = None
        camera: Camera | None = None
"""


def test_generated_python_builds_the_declared_types(package, tmp_path):
    import ast
    import importlib
    from typing import get_args

    from SpiriSynq.values import hints_of

    name = package({"types.py": LINKED})
    assert invoke("schema", "export", name, "--out", "schemas")[0] == 0
    schemas = sorted(str(p) for p in (tmp_path / "schemas").glob("*.json"))
    generated = f"gen_{uuid.uuid4().hex[:8]}"
    code, stdout, err = invoke(
        "schema", "generate", "--lang", "python", *schemas, "--out", generated
    )
    assert code == 0 and "warning" not in err, err
    files = sorted(d["file"].rsplit("/", 1)[1] for d in documents(stdout))
    assert files == [
        "_linked_dock_truck.py", "camera.py", "camera.pyi", "dock.py", "dock.pyi",
        "rover.py", "rover.pyi", "truck.py", "truck.pyi",
    ]  # fmt: skip
    assert "9 written, 0 already current" in err
    for stub in (tmp_path / generated).glob("*.pyi"):
        ast.parse(stub.read_text(), str(stub))
    declared = importlib.import_module(f"{name}.types")
    modules = {
        n: importlib.import_module(f"{generated}.{n.lower()}")
        for n in ("Camera", "Rover", "Dock", "Truck")
    }
    built = {n: getattr(m, n) for n, m in modules.items()}
    for n, cls in built.items():
        assert get_schema(cls) == get_schema(getattr(declared, n)), n
    assert get_args(hints_of(built["Rover"])["camera"])[0] is built["Camera"]
    assert get_args(hints_of(built["Rover"])["buddy"])[0] is built["Rover"]
    assert get_args(hints_of(built["Truck"])["home"])[0] is built["Dock"]
    assert get_args(hints_of(built["Dock"])["docked"])[0] is built["Truck"]
    assert get_args(hints_of(built["Truck"])["camera"])[0] is built["Camera"]
    stub = (tmp_path / generated / "rover.pyi").read_text()
    assert "    camera: Camera | None = ...\n" in stub and "from .camera import Camera\n" in stub
    assert "    def set_limit(self, *, percent: int, hard: bool = ...) -> int: ...\n" in stub

    code, stdout, err = invoke(
        "schema", "generate", "-l", "python", *schemas, "-o", generated, "--check"
    )
    assert code == 0 and not stdout and "All 9 generated files are current" in err
    (tmp_path / generated / "rover.pyi").write_text("")
    code, stdout, err = invoke(
        "schema", "generate", "-l", "python", *schemas, "-o", generated, "--check"
    )
    assert code == 1 and "1 of 9 generated files differ from the schemas" in err
    assert [d["state"] for d in documents(stdout)] == ["differs"]

    code, stdout, err = invoke("schema", "generate", "--lang", "ts", *schemas, "--out", "ts")
    assert code == 0 and sorted(p.name for p in (tmp_path / "ts").iterdir()) == [
        "Camera.ts", "Dock.ts", "Rover.ts", "Truck.ts",
    ]  # fmt: skip
    assert " as const;\n" in (tmp_path / "ts" / "Rover.ts").read_text()


def test_generate_warns_of_links_to_types_it_has_no_schema_for(package, tmp_path):
    name = package({"types.py": LINKED})
    invoke("schema", "export", name, "--out", "schemas")
    code, stdout, err = invoke(
        "schema", "generate", "--lang", "python", "schemas/Rover.schema.json", "--out", "gen"
    )
    assert code == 0 and len(documents(stdout)) == 2
    assert "warning:" in err and "Rover at /properties/camera links to" in err
    assert "none of the schemas given" in err


def test_generate_refuses_what_it_cant_read(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    code, stdout, err = invoke(
        "schema", "generate", "--lang", "python", "nowhere.json", "--out", "gen"
    )
    assert code == 1 and not stdout and "can't read nowhere.json" in err
    (tmp_path / "bad.json").write_text("{not json")
    code, _, err = invoke("schema", "generate", "--lang", "python", "bad.json", "--out", "gen")
    assert code == 1 and "can't read bad.json" in err
    (tmp_path / "wrong.json").write_text('{"$schema": "nope"}')
    code, _, err = invoke("schema", "generate", "--lang", "python", "wrong.json", "--out", "gen")
    assert code == 1 and "wrong.json: /$schema: `$schema` must be" in err
    code, _, _ = invoke("schema", "generate", "--lang", "cobol", "wrong.json", "--out", "gen")
    assert code == 2  # a usage error
