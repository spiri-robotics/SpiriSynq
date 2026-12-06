//! The generator as the npm command line sees it: JSON text in, generated modules out, with the
//! same messages `synq schema generate` prints.

use serde_json::{Value as Json, json};
use spirisynq_schema::generate::{Input, Lang};
use spirisynq_web::codegen;
use spirisynq_yaml::Value;

fn id(n: u32) -> String {
    format!("urn:uuid:1a2b3c4d-0000-4000-8000-0000000000{n:02}:1")
}

/// A schema file's JSON text for a type named `title`, linking to type `link` when given.
fn schema(n: u32, title: &str, link: Option<u32>) -> String {
    let mut properties = serde_json::Map::new();
    if let Some(to) = link {
        properties.insert(
            "home".into(),
            json!({
                "type": ["string", "null"],
                "x-yaml-tag": "!Link",
                "x-link": id(to),
                "default": null,
            }),
        );
    }
    properties.insert("name".into(), json!({"type": "string", "default": ""}));
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        "$id": id(n),
        "title": title,
        "type": "object",
        "properties": Json::Object(properties),
    })
    .to_string()
}

fn inputs(items: &[(&str, String)]) -> String {
    let given: Vec<Json> = items
        .iter()
        .map(|(file, text)| json!({"file": file, "text": text}))
        .collect();
    Json::Array(given).to_string()
}

fn answer(lang: &str, items: &[(&str, String)]) -> Json {
    let text = codegen::generate(lang, &inputs(items)).unwrap_or_else(|e| panic!("{e}"));
    serde_json::from_str(&text).expect("the answer is JSON")
}

/// The generator alone, on the same files: what the wrapper must reproduce.
fn direct(lang: Lang, items: &[(&str, String)]) -> Vec<(String, Option<String>, String)> {
    let read: Vec<(String, String, Value)> = items
        .iter()
        .map(|(file, text)| {
            (
                file.to_string(),
                text.clone(),
                codegen::read_schema(text).unwrap(),
            )
        })
        .collect();
    let given: Vec<Input<'_>> = read
        .iter()
        .map(|(file, text, schema)| Input { file, text, schema })
        .collect();
    spirisynq_schema::generate::generate(lang, &given)
        .unwrap_or_else(|e| panic!("{e}"))
        .files
        .into_iter()
        .map(|f| (f.path, f.type_id, f.contents))
        .collect()
}

#[test]
fn typescript_modules_come_out_of_the_generator_unchanged() {
    let items = [
        ("schemas/Crate.schema.json", schema(1, "Crate", None)),
        ("schemas/Depot.schema.json", schema(2, "Depot", Some(1))),
    ];
    let got = answer("ts", &items);
    let files = got["files"].as_array().expect("a list of files");
    assert_eq!(files.len(), 2, "{got}");
    let names: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(names, ["Crate.ts", "Depot.ts"]);
    assert!(got["warnings"].as_array().expect("a list").is_empty());

    let from_wrapper: Vec<(String, Option<String>, String)> = files
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_string(),
                Some(f["type"].as_str().unwrap().to_string()),
                f["contents"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(from_wrapper, direct(Lang::TypeScript, &items));

    // Each module names the schema file it came from, so a reader can find its source.
    assert!(
        files[1]["contents"]
            .as_str()
            .unwrap()
            .contains("Depot.schema.json")
    );
}

#[test]
fn python_modules_and_stubs_come_from_the_same_call() {
    let items = [("schemas/Crate.schema.json", schema(1, "Crate", None))];
    let got = answer("python", &items);
    let names: Vec<&str> = got["files"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["crate.py", "crate.pyi"]);
    assert_eq!(
        got["files"][0]["type"].as_str().unwrap(),
        id(1),
        "a module carries the type it builds"
    );
}

#[test]
fn a_link_to_a_type_with_no_schema_here_is_a_warning() {
    // The module is still written: the field holds an object whose fields this type doesn't know.
    let items = [("schemas/Depot.schema.json", schema(2, "Depot", Some(1)))];
    let got = answer("ts", &items);
    let warnings = got["warnings"].as_array().expect("a list");
    assert_eq!(
        warnings[0].as_str().unwrap(),
        format!(
            "schemas/Depot.schema.json: Depot at /properties/home links to {}, which none of the \
             schemas given is for: it holds an object whose fields it doesn't know",
            id(1)
        ),
        "{got}"
    );
    assert_eq!(warnings.len(), 1);
}

#[test]
fn a_schema_without_a_title_fails_the_way_the_generator_says() {
    let broken = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        "$id": id(3),
        "type": "object",
        "properties": {},
    })
    .to_string();
    let message = codegen::generate("ts", &inputs(&[("schemas/Nope.schema.json", broken)]))
        .expect_err("a schema with no `title` has no type to name");
    assert_eq!(
        message,
        "schemas/Nope.schema.json: it has no `title` to name the generated type"
    );
}

#[test]
fn a_language_that_has_no_generator_names_the_two_there_are() {
    let message =
        codegen::generate("cobol", &inputs(&[])).expect_err("there is no cobol generator");
    assert_eq!(
        message,
        "there's no generator for `cobol`: the languages are python and ts"
    );
}

#[test]
fn inputs_that_arent_the_shape_asked_for_are_refused() {
    let message =
        codegen::generate("ts", "{\"file\": \"x\"}").expect_err("an object is not a list");
    assert!(
        message.starts_with("the inputs aren't a JSON array:"),
        "{message}"
    );

    let message =
        codegen::generate("ts", "[{\"text\": \"{}\"}]").expect_err("an input needs a name");
    assert_eq!(message, "an input has no `file`");

    let message =
        codegen::generate("ts", "[{\"file\": \"a.json\"}]").expect_err("an input needs its schema");
    assert_eq!(message, "an input has no `text`");

    let message = codegen::generate("ts", &inputs(&[("a.json", "{".to_string())]))
        .expect_err("a schema file that isn't JSON");
    assert!(message.contains("EOF while parsing"), "{message}");
}

/// A field of a map, as a value.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Map(fields) = value else {
        panic!("not a map: {value:?}");
    };
    fields
        .iter()
        .find(|(k, _)| matches!(k, Value::String(s) if s == key))
        .map(|(_, v)| v)
}

#[test]
fn a_compiled_module_becomes_bytes_and_the_rest_stays_text() {
    // JSON has no bytes: an exported schema writes a compiled module base64, and the generator
    // reads it back as bytes, so the generated module embeds the same code.
    let read = codegen::read_schema(
        &json!({"x-wasm": {"m": {"loader": "wasm", "source": "AGFzbQEAAAA="}}}).to_string(),
    )
    .expect("a schema");
    let source = get(get(&read, "x-wasm").expect("x-wasm"), "m")
        .and_then(|m| get(m, "source"))
        .expect("source");
    assert_eq!(
        source,
        &Value::Binary(vec![0, 97, 115, 109, 1, 0, 0, 0]),
        "the base64 became bytes"
    );

    // A loader that isn't `wasm`, and a source that isn't base64, stay as they were written.
    let other = codegen::read_schema(
        &json!({"x-wasm": {"m": {"loader": "extism", "source": "not base64!!"}}}).to_string(),
    )
    .expect("a schema");
    assert_eq!(
        get(get(&other, "x-wasm").expect("x-wasm"), "m").and_then(|m| get(m, "source")),
        Some(&Value::String("not base64!!".into()))
    );

    let undecodable = codegen::read_schema(
        &json!({"x-wasm": {"m": {"loader": "wasm", "source": "~~~"}}}).to_string(),
    )
    .expect("a schema");
    assert_eq!(
        get(get(&undecodable, "x-wasm").expect("x-wasm"), "m").and_then(|m| get(m, "source")),
        Some(&Value::String("~~~".into())),
        "text that isn't base64 is left alone"
    );

    // `x-wasm` that isn't a map, and an entry that isn't one, pass through.
    let odd = codegen::read_schema(&json!({"x-wasm": [1, 2]}).to_string()).expect("a schema");
    assert!(matches!(get(&odd, "x-wasm"), Some(Value::Seq(_))));
    let entry = codegen::read_schema(&json!({"x-wasm": {"m": [1]}}).to_string()).expect("a schema");
    assert!(matches!(
        get(get(&entry, "x-wasm").expect("x-wasm"), "m"),
        Some(Value::Seq(_))
    ));

    // A schema with no `x-wasm` at all, and one that isn't JSON.
    let top = codegen::read_schema("[1, 2]").expect("a list isn't a schema map");
    assert!(matches!(top, Value::Seq(_)));
    let plain = codegen::read_schema(&json!({"title": "Plain"}).to_string()).expect("a schema");
    assert_eq!(get(&plain, "title"), Some(&Value::String("Plain".into())));
    let message = codegen::read_schema("{").expect_err("not JSON");
    assert!(message.contains("EOF while parsing"), "{message}");
}
