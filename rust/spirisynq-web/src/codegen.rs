//! The schema generator, for the npm command line: schema files in as JSON text, generated
//! modules out. `synq schema generate` and `npx spirisynq schema generate` call the same
//! [`spirisynq_schema::generate`] behind this, so both write the same modules.
//!
//! This is a build-time tool: a page never needs it. It's a feature (`gen`, on by default) so
//! `ts/build-core.sh` builds the browser module with `--no-default-features` and the size a page
//! downloads does not grow.

use std::str::FromStr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value as Json, json};
use spirisynq_schema::generate::{Input, Lang};
use spirisynq_yaml::Value;

use crate::bridge::json_value;

/// A schema file's JSON text, with a `wasm` loader's source as bytes: what the generator reads.
///
/// JSON has no bytes, so an exported schema writes a compiled module base64. The generator wants
/// the bytes themselves, which is what the generated module embeds.
pub fn read_schema(text: &str) -> Result<Value, String> {
    let given: Json = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut value = json_value(&given);
    if let Value::Map(root) = &mut value {
        let wasm = root
            .iter_mut()
            .find(|(key, _)| matches!(key, Value::String(k) if k == "x-wasm"))
            .map(|(_, entry)| entry);
        if let Some(Value::Map(entries)) = wasm {
            for (_, entry) in entries.iter_mut() {
                decode_source(entry);
            }
        }
    }
    Ok(value)
}

/// One `x-wasm` entry: its `source` becomes bytes when its loader is `wasm`.
fn decode_source(entry: &mut Value) {
    let Value::Map(fields) = entry else {
        return;
    };
    let loads_wasm = fields.iter().any(|(key, value)| {
        matches!(
            (key, value),
            (Value::String(k), Value::String(v)) if k == "loader" && v == "wasm"
        )
    });
    if !loads_wasm {
        return;
    }
    for (key, value) in fields.iter_mut() {
        if !matches!(key, Value::String(k) if k == "source") {
            continue;
        }
        if let Value::String(text) = value
            && let Ok(bytes) = BASE64.decode(text)
        {
            *value = Value::Binary(bytes);
        }
    }
}

/// Generate modules from schema files, and answer what the Python CLI would print.
///
/// `inputs` is a JSON array of `{"file": <path>, "text": <schema>}`; `file` only names the schema
/// in messages. The answer is `{"files": [{"path", "type", "contents"}], "warnings": [...]}`, in
/// the generator's own order: each `path` is relative to the directory the caller writes into.
/// An `Err` is the message, which is the generator's own: the same text for the same schemas in
/// either language.
pub fn generate(lang: &str, inputs: &str) -> Result<String, String> {
    let lang = Lang::from_str(lang).map_err(|e| e.to_string())?;
    let given: Vec<Json> =
        serde_json::from_str(inputs).map_err(|e| format!("the inputs aren't a JSON array: {e}"))?;
    let mut read: Vec<(String, String, Value)> = Vec::new();
    for item in &given {
        let file = item
            .get("file")
            .and_then(Json::as_str)
            .ok_or("an input has no `file`")?;
        let text = item
            .get("text")
            .and_then(Json::as_str)
            .ok_or("an input has no `text`")?;
        read.push((file.to_string(), text.to_string(), read_schema(text)?));
    }
    let inputs: Vec<Input<'_>> = read
        .iter()
        .map(|(file, text, schema)| Input { file, text, schema })
        .collect();
    match spirisynq_schema::generate::generate(lang, &inputs) {
        Ok(got) => {
            let files: Vec<Json> = got
                .files
                .iter()
                .map(|file| {
                    json!({
                        "path": file.path,
                        "type": file.type_id,
                        "contents": file.contents,
                    })
                })
                .collect();
            let warnings: Vec<Json> = got
                .warnings
                .iter()
                .map(|w| Json::String(w.clone()))
                .collect();
            Ok(json!({"files": files, "warnings": warnings}).to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}
