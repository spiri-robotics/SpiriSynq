//! Code generated from schema files: Python modules and stubs, and TypeScript modules.

use spirisynq_schema::Source;
use spirisynq_schema::generate::{GenerateError, Generated, Input, Lang, generate};
use spirisynq_yaml::Value;

const DIALECT: &str =
    "$schema: https://json-schema.org/draft/2020-12/schema\nx-spirisynq-schema: 3\n";

fn id(n: u32) -> String {
    format!("urn:uuid:1a2b3c4d-0000-4000-8000-0000000000{n:02}:1")
}

/// A schema for a type named `title`, its `$id` from `n`, with `body` appended.
fn schema(n: u32, title: &str, body: &str) -> (String, String, Value) {
    let text = format!("{DIALECT}$id: {}\ntitle: {title}\n{body}", id(n));
    let value = spirisynq_yaml::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    (format!("schemas/{title}.schema.json"), text, value)
}

fn run(lang: Lang, schemas: &[(String, String, Value)]) -> Result<Generated, GenerateError> {
    let inputs: Vec<Input<'_>> = schemas
        .iter()
        .map(|(file, text, schema)| Input { file, text, schema })
        .collect();
    generate(lang, &inputs)
}

fn ok(lang: Lang, schemas: &[(String, String, Value)]) -> Generated {
    run(lang, schemas).unwrap_or_else(|e| panic!("{e}"))
}

fn file<'a>(generated: &'a Generated, path: &str) -> &'a str {
    let found = generated.files.iter().find(|f| f.path == path);
    &found
        .unwrap_or_else(|| panic!("no {path} in {:?}", generated.files))
        .contents
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).collect()
}

const ROVER: &str = r##"description: A "rover", with a \ in its doc.
properties:
  speed: {type: number, default: 1.5}
  armed: {type: boolean}
  blob: {type: string, x-yaml-tag: "!!binary"}
  coded: {type: string, contentEncoding: base64}
  counts: {type: object, x-key-type: integer, additionalProperties: {type: number}}
  names: {type: object, additionalProperties: {type: string}}
  free_map: {type: object}
  tags: {type: array, uniqueItems: true, items: {type: string}}
  pair: {type: array, prefixItems: [{type: integer}, {type: string}]}
  nothing: {type: array, maxItems: 0}
  items: {type: array}
  mode: {enum: [drive, "a \"b\"", "x\\y\nz\x01", 1, true, false, null]}
  odd_enum: {enum: [1.5]}
  frame: {type: string, x-yaml-tag: "!Frame"}
  count: {type: integer, x-yaml-tag: "!Count"}
  ratio: {type: number, x-yaml-tag: "!Ratio"}
  core_tag: {type: number, x-yaml-tag: "!!float"}
  bad_tag: {type: string, x-yaml-tag: "!not-a-name"}
  alt: {anyOf: [{type: integer}, {type: string}, {type: integer}]}
  loose: {anyOf: [{type: integer}, true]}
  maybe: {type: [integer, "null"]}
  nil: {type: "null"}
  gps: {anyOf: [{$ref: "#/$defs/Gps"}, {type: "null"}]}
  place: {$ref: "#/$defs/Place"}
  options: {$ref: "#/$defs/Options"}
  spec: {$ref: "https://json-schema.org/draft/2020-12/schema"}
  elsewhere: {$ref: "other.json"}
  odd_def: {$ref: "#/$defs/odd-name"}
  link: {type: string, x-yaml-tag: "!Link"}
  buddy: {anyOf: [{type: string, x-yaml-tag: "!Link", x-link: "urn:uuid:1a2b3c4d-0000-4000-8000-000000000001:1"}, {type: "null"}]}
  anything: true
  empty: {}
  weird: {type: something}
  "@video": {type: string, x-yaml-tag: "!!binary"}
  not-a-name: {type: integer}
x-remote-methods:
  set_limit:
    parameters:
      type: object
      properties: {percent: {type: integer}, hard: {type: boolean, default: false}}
      required: [percent]
    returns: {type: integer}
  count_down:
    parameters: {type: object, properties: {start: {type: integer, default: 3}}}
    returns: {type: integer}
    x-generator: true
  ping:
    parameters: {type: object, properties: {}}
  pong:
    parameters: {type: object}
$defs:
  Gps:
    type: object
    x-yaml-tag: "!Gps"
    required: [latitude]
    x-sync: fields
    properties:
      latitude: {type: number, x-priority: interactive_high}
      fix: {$ref: "#/$defs/Fix"}
  Fix:
    type: object
    x-yaml-tag: "!Fix"
    title: GpsFix
    properties: {}
  Place:
    type: object
    x-yaml-tag: "!Place"
    properties: {name: {type: string}, floor: {type: integer}}
  Options:
    type: object
    properties: {}
    required: []
  odd-name:
    type: object
    x-yaml-tag: "!Odd"
    properties: {}
"##;

#[test]
fn a_stub_spells_out_the_type() {
    let generated = ok(Lang::Python, &[schema(1, "Rover", ROVER)]);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let paths: Vec<&str> = generated.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["rover.py", "rover.pyi"]);
    assert!(
        generated
            .files
            .iter()
            .all(|f| f.type_id.as_deref() == Some(id(1).as_str()))
    );
    let stub = file(&generated, "rover.pyi");
    let stub_lines = lines(stub);
    for expected in [
        "\"\"\"Rover, built from Rover.schema.json by `synq schema generate`: regenerate it, don't \
         edit it.\"\"\"",
        "from collections.abc import Iterator",
        "from dataclasses import dataclass",
        "from typing import Any, Literal",
        "from SpiriSynq.link import Link",
        "from SpiriSynq.remote_callables import remote_method",
        "from SpiriSynq.syncable_objects import SubSyncableDataclass, SyncableObject",
        "class Rover(SyncableObject):",
        "\"\"\"A \\\"rover\\\", with a \\\\ in its doc.\"\"\"",
        "speed: float = ...",
        "armed: bool = ...",
        "blob: bytes = ...",
        "coded: bytes = ...",
        "counts: dict[int, float] = ...",
        "names: dict[str, str] = ...",
        "free_map: dict[str, Any] = ...",
        "tags: set[str] = ...",
        "pair: tuple[int, str] = ...",
        "nothing: tuple[()] = ...",
        "items: list[Any] = ...",
        "mode: Literal[\"drive\", \"a \\\"b\\\"\", \"x\\\\y\\nz\\x01\", 1, True, False, None] = ...",
        "odd_enum: Any = ...",
        "frame: Frame = ...",
        "count: Count = ...",
        "ratio: Ratio = ...",
        "core_tag: float = ...",
        "bad_tag: str = ...",
        "alt: int | str = ...",
        "loose: Any = ...",
        "maybe: int | None = ...",
        "nil: None = ...",
        "gps: Gps | None = ...",
        "place: Place = ...",
        "options: dict[str, Any] = ...",
        "spec: dict[str, Any] = ...",
        "elsewhere: Any = ...",
        "odd_def: Odd = ...",
        "link: Link = ...",
        "buddy: Rover | None = ...", // a link to its own type
        "anything: Any = ...",
        "empty: Any = ...",
        "weird: Any = ...",
        "video: bytes = ...",
        "@remote_method",
        "def set_limit(self, *, percent: int, hard: bool = ...) -> int: ...",
        "def count_down(self, *, start: int = ...) -> Iterator[int]: ...",
        "def ping(self) -> Any: ...",
        "def pong(self) -> Any: ...",
        "class Frame(str):",
        "class Count(int):",
        "class Ratio(float):",
        "yaml_tag: str",
        "class Gps(SubSyncableDataclass):",
        "latitude: float = ...",
        "fix: GpsFix = ...",
        "class GpsFix:",
        "class Place:",
        "name: str = ...",
        "class Odd:",
        "pass",
    ] {
        assert!(stub_lines.contains(&expected), "no `{expected}` in\n{stub}");
    }
    assert!(!stub.contains("not-a-name"), "{stub}");
    assert_eq!(stub.matches("class Frame(").count(), 1);
    assert_eq!(stub.matches("class Gps(").count(), 1);

    let module = file(&generated, "rover.py");
    assert!(module.contains("from SpiriSynq.schema import class_from_schema, read_schema_text\n"));
    assert!(
        module.contains("_ROVER = read_schema_text('''$schema:"),
        "{module}"
    );
    // Embedded as the text it is, with backslashes escaped.
    assert!(
        module.contains(r#"description: A "rover", with a \\ in its doc."#),
        "{module}"
    );
    assert!(
        module.ends_with("Rover = class_from_schema(_ROVER)\n"),
        "{module}"
    );
}

#[test]
fn a_minimal_stub_imports_only_what_it_uses() {
    let generated = ok(
        Lang::Python,
        &[schema(1, "GPSFix", "properties: {fix: {type: integer}}\n")],
    );
    let stub = file(&generated, "gps_fix.pyi");
    assert!(!stub.contains("typing") && !stub.contains("Iterator") && !stub.contains("Link"));
    assert!(
        !stub.contains("remote_method") && !stub.contains("SubSyncable"),
        "{stub}"
    );
    assert!(stub.contains("from SpiriSynq.syncable_objects import SyncableObject\n"));
    assert!(lines(stub).contains(&"fix: int = ..."));
    let names = ["Rover2D", "GpsFix", "HTTPServer", "already_snake", "A"];
    let modules: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let generated = ok(Lang::Python, &[schema(i as u32 + 1, n, "")]);
            generated.files[0].path.clone()
        })
        .collect();
    assert_eq!(
        modules,
        [
            "rover2_d.py",
            "gps_fix.py",
            "http_server.py",
            "already_snake.py",
            "a.py"
        ]
    );
}

const WASM: &str = r#"properties:
  speed: {type: number}
x-wasm:
  fast:
    role: property
    loader: python
    entry: fast
    source: "def fast(self): return self.speed > 2"
    returns: {type: boolean}
  vague:
    role: property
    loader: python
    entry: vague
    source: "def vague(self): return 1"
  scaled:
    role: method
    loader: python
    entry: scaled
    source: "def scaled(self, factor=2.0): return self.speed * factor"
    params: {type: object, properties: {factor: {type: number, default: 2.0}}}
    returns: {type: number}
  bare:
    role: method
    loader: python
    entry: bare
    source: "def bare(self): return 1"
  smooth:
    role: mirror_callback
    loader: python
    entry: smooth
    source: "def smooth(self, value): pass"
    of: [speed]
"#;

#[test]
fn a_stub_has_the_wasm_members_called_on_this_side() {
    let mut body = String::new();
    for line in WASM.lines() {
        body.push_str(line);
        body.push('\n');
        if let Some(source) = line.trim().strip_prefix("source: ") {
            let hash = Source::Text(source.trim_matches('"').into()).hash();
            body.push_str(&format!("    hash: \"{hash}\"\n"));
        }
    }
    let generated = ok(Lang::Python, &[schema(1, "Rover", &body)]);
    let stub = file(&generated, "rover.pyi");
    let stub_lines = lines(stub);
    for expected in [
        "@property",
        "def fast(self) -> bool: ...",
        "def vague(self) -> Any: ...",
        "def bare(self) -> Any: ...",
        "def scaled(self, *, factor: float = ...) -> float: ...",
    ] {
        assert!(stub_lines.contains(&expected), "no `{expected}` in\n{stub}");
    }
    assert!(!stub.contains("smooth"), "{stub}");
}

fn linking(n: u32, title: &str, to: &[u32]) -> (String, String, Value) {
    let mut body = String::from(if to.is_empty() {
        "properties: {}\n"
    } else {
        "properties:\n"
    });
    for (i, target) in to.iter().enumerate() {
        body.push_str(&format!(
            "  link{i}: {{anyOf: [{{type: string, x-yaml-tag: \"!Link\", x-link: \"{}\"}}, {{type: \"null\"}}]}}\n",
            id(*target)
        ));
    }
    schema(n, title, &body)
}

#[test]
fn links_import_the_types_linked_to() {
    // Camera <- Rover -> Gimbal (not given)
    let schemas = [linking(1, "Rover", &[2, 3]), linking(2, "Camera", &[])];
    let generated = ok(Lang::Python, &schemas);
    assert_eq!(generated.warnings.len(), 1);
    let warning = &generated.warnings[0];
    assert!(warning.starts_with("schemas/Rover.schema.json: Rover at /properties/link1/anyOf/0"));
    assert!(warning.contains(&id(3)) && warning.contains("none of the schemas given"));
    let module = file(&generated, "rover.py");
    assert!(
        module.contains("\nfrom .camera import Camera\n\n_ROVER = "),
        "{module}"
    );
    assert!(module.contains(&format!(
        "Rover = class_from_schema(_ROVER, links={{\"{}\": Camera}})\n",
        id(2)
    )));
    let stub = file(&generated, "rover.pyi");
    assert!(stub.contains("\nfrom .camera import Camera\n"), "{stub}");
    assert!(lines(stub).contains(&"link0: Camera | None = ..."));
    assert!(lines(stub).contains(&"link1: Link | None = ..."));
    assert!(!file(&generated, "camera.py").contains("links="));

    let generated = ok(Lang::TypeScript, &schemas);
    let paths: Vec<&str> = generated.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["Camera.ts", "Rover.ts"]);
    let rover = file(&generated, "Rover.ts");
    assert!(rover.starts_with("// Rover, built from Rover.schema.json by `schema generate`"));
    // A relative import needs its `.js`: Node's ESM and `--moduleResolution nodenext` resolve
    // nothing without it, which is how these modules are read.
    assert!(rover.contains(
        "import { synq } from \"spirisynq\";\nimport { Camera } from \"./Camera.js\";\n"
    ));
    assert!(rover.contains("export const schema = $schema:"), "{rover}"); // the text as it is
    assert!(
        rover.contains(&format!("    \"{}\": () => Camera,\n", id(2))),
        "{rover}"
    );
    assert!(
        file(&generated, "Camera.ts").ends_with("export const Camera = synq.fromSchema(schema);\n")
    );
}

#[test]
fn types_that_link_to_each_other_are_built_together() {
    // Rover <-> Dock -> Camera, and Beacon -> Beacon
    let schemas = [
        linking(1, "Rover", &[2]),
        linking(2, "Dock", &[1, 3]),
        linking(3, "Camera", &[]),
        linking(4, "Beacon", &[4]),
        linking(5, "Mast", &[3]),
    ];
    let generated = ok(Lang::Python, &schemas);
    assert!(generated.warnings.is_empty());
    let shared = generated
        .files
        .iter()
        .find(|f| f.path == "_linked_rover_dock.py")
        .expect("shared");
    assert_eq!(shared.type_id, None);
    let shared = &shared.contents;
    assert!(
        shared.starts_with("\"\"\"Rover and Dock, built together from their schemas"),
        "{shared}"
    );
    assert!(
        shared.contains("from SpiriSynq.schema import classes_from_schemas, read_schema_text\n")
    );
    assert!(
        shared.contains("\nfrom .camera import Camera\n"),
        "{shared}"
    );
    assert!(
        shared.contains("_ROVER = read_schema_text('''")
            && shared.contains("_DOCK = read_schema_text('''")
    );
    assert!(shared.contains(&format!(
        "_CLASSES = classes_from_schemas([_ROVER, _DOCK], links={{\"{}\": Camera}})\n",
        id(3)
    )));
    assert!(
        shared.ends_with("Rover = _CLASSES[_ROVER[\"$id\"]]\nDock = _CLASSES[_DOCK[\"$id\"]]\n")
    );
    let rover = file(&generated, "rover.py");
    assert!(rover.contains("from ._linked_rover_dock import Rover\n\n__all__ = [\"Rover\"]\n"));
    assert!(file(&generated, "rover.pyi").contains("\nfrom .dock import Dock\n"));
    assert!(file(&generated, "beacon.py").ends_with("Beacon = class_from_schema(_BEACON)\n"));

    let generated = ok(Lang::TypeScript, &schemas);
    let dock = file(&generated, "Dock.ts");
    assert!(
        dock.contains(&format!("    \"{}\": () => Rover,\n", id(1))),
        "{dock}"
    );
    assert!(
        dock.contains(&format!("    \"{}\": () => Camera,\n", id(3))),
        "{dock}"
    );
    assert!(!file(&generated, "Beacon.ts").contains("links"));
}

#[test]
fn group_names_list_every_type() {
    let schemas = [
        linking(1, "Ant", &[2]),
        linking(2, "Bee", &[3]),
        linking(3, "Cat", &[1]),
    ];
    let generated = ok(Lang::Python, &schemas);
    let shared = file(&generated, "_linked_ant_bee_cat.py");
    assert!(
        shared.starts_with("\"\"\"Ant, Bee and Cat, built together"),
        "{shared}"
    );
}

#[test]
fn schemas_it_cant_generate_from() {
    let fail =
        |schemas: &[(String, String, Value)]| run(Lang::Python, schemas).unwrap_err().to_string();
    let (path, text, _) = schema(1, "Rover", "");
    let bad = spirisynq_yaml::parse("$schema: nope\n").unwrap();
    let message = fail(&[(path.clone(), text.clone(), bad)]);
    assert!(
        message.starts_with("schemas/Rover.schema.json: /$schema: "),
        "{message}"
    );
    let untitled = spirisynq_yaml::parse(&format!("{DIALECT}$id: {}\n", id(1))).unwrap();
    let message = fail(&[(path.clone(), text.clone(), untitled)]);
    assert!(
        message.ends_with("it has no `title` to name the generated type"),
        "{message}"
    );
    let message = fail(&[schema(1, "\"not a name\"", "")]);
    assert!(
        message.contains("its `title`, \"not a name\", names the generated type"),
        "{message}"
    );
    let message = fail(&[schema(1, "class", "")]);
    assert!(message.contains("must be an identifier"), "{message}");
    let message = fail(&[schema(1, "Rover", ""), schema(1, "Other", "")]);
    assert!(message.ends_with(&format!(
        "schemas/Rover.schema.json is also a schema for the type {}",
        id(1)
    )));
    let message = fail(&[schema(1, "Rover", ""), schema(2, "Rover", "")]);
    assert!(
        message.ends_with("is also a schema for types named Rover"),
        "{message}"
    );
}

#[test]
fn languages_by_name() {
    assert_eq!("python".parse::<Lang>(), Ok(Lang::Python));
    assert_eq!("py".parse::<Lang>(), Ok(Lang::Python));
    assert_eq!("ts".parse::<Lang>(), Ok(Lang::TypeScript));
    assert_eq!("typescript".parse::<Lang>(), Ok(Lang::TypeScript));
    let err = "cobol".parse::<Lang>().unwrap_err();
    assert_eq!(
        err.to_string(),
        "there's no generator for `cobol`: the languages are python and ts"
    );
    let _: &dyn std::error::Error = &err;
}

#[test]
fn embedded_text_reads_back_as_it_was() {
    let (path, _, value) = schema(1, "Rover", "");
    let text = "{\"title\": \"it's\\n\\u0001\"}".to_string();
    let generated = ok(Lang::Python, &[(path, text, value)]);
    let module = file(&generated, "rover.py");
    assert!(
        module.contains(r#"read_schema_text('''{"title": "it\'s\\n\\u0001"}''')"#),
        "{module}"
    );
}

#[test]
fn nullable_link_to_an_already_generated_type() {
    let camera = linking(1, "Camera", &[]);
    let body = format!(
        "properties:\n  lens: {{type: [string, \"null\"], x-yaml-tag: \"!Link\", x-link: \"{}\"}}\n",
        id(1)
    );
    let generated = ok(Lang::Python, &[camera, schema(2, "_Sensor", &body)]);
    assert!(file(&generated, "_sensor.py").contains("from .camera import Camera"));
    assert!(lines(file(&generated, "_sensor.pyi")).contains(&"lens: Camera | None = ..."));
}
