//! The 1.0 wire protocol: keys, encodings, and the payloads the core writes and reads itself.

use spirisynq_schema::TypeId;
use spirisynq_yaml::Value;

use crate::notice::{Metadata, ReplyError};
use crate::transport::{Payload, Sample, Zid};

/// The encoding of every payload the core writes, and of every payload it decodes.
pub const YAML: &str = "application/yaml";

/// The encoding of the reply that ends a successful answer, with an empty payload. A stream that
/// ends without it was cut short.
pub const DONE: &str = "x-spirisynq/done";

/// The query an owner answers with its full state, one reply per field.
pub const REHYDRATE: &str = "sr_rehydrate";
/// The query an owner answers with its [`Metadata`]; also mounted under `sr_metadata/<type>`.
pub const METADATA: &str = "sr_metadata";
/// The query an owner answers with its type's schema.
pub const OBJECT_SCHEMA: &str = "sr_object_schema";
/// Mounts the schema under `sr_type_schema/<type>`.
pub const TYPE_SCHEMA: &str = "sr_type_schema";
/// Liveliness tokens: `<topic>/sr_alive/<zid of the owner's session>`.
pub const ALIVE: &str = "sr_alive";
/// The query an owner answers with a piece of its type's WASM code, by hash:
/// `sr_code/<hex digest>`. The reply's payload is the code's bytes, as hashed.
pub const CODE: &str = "sr_code";

/// Code longer than this, in bytes, is left out of the schema an owner serves, and fetched by
/// its hash instead.
pub const INLINE_LIMIT: usize = 16 * 1024;

/// The schema as an owner serves it: code longer than [`INLINE_LIMIT`] left out.
pub(crate) fn served_schema(schema: &Value) -> Value {
    let mut schema = schema.clone();
    let Value::Map(root) = &mut schema else { return schema };
    for (key, wasm) in root.iter_mut() {
        if *key != Value::String("x-wasm".into()) {
            continue;
        }
        let Value::Map(entries) = wasm else { continue };
        for (_, entry) in entries.iter_mut() {
            let Value::Map(fields) = entry else { continue };
            fields.retain(|(k, v)| {
                let long = match v {
                    Value::String(s) => s.len() > INLINE_LIMIT,
                    Value::Binary(b) => b.len() > INLINE_LIMIT,
                    _ => false,
                };
                !(*k == Value::String("source".into()) && long)
            });
        }
    }
    schema
}

pub(crate) fn key(topic: &str, rest: &str) -> String {
    format!("{topic}/{rest}")
}

/// The type mounts of `sr_metadata` or `sr_type_schema`: one per type the object is.
pub(crate) fn type_keys<'a>(
    topic: &'a str,
    base: &'a str,
    types: impl Iterator<Item = &'a TypeId> + 'a,
) -> impl Iterator<Item = String> + 'a {
    types.map(move |t| format!("{topic}/{base}/{}", t.key_chunk()))
}

/// A value written the usual way: YAML, with the encoding that says so. A binding needs this for
/// a field hook's `send_value`, which sends the sample itself rather than going through
/// [`set_field`](crate::session::Session::set_field).
pub fn yaml_sample(value: &Value) -> Result<Sample, spirisynq_yaml::Error> {
    let text = spirisynq_yaml::to_string(value)?;
    Ok(Sample::new(Payload::from(text.into_bytes()), YAML))
}

pub(crate) fn done_sample() -> Sample {
    Sample::new(Payload::from(Vec::new()), DONE)
}

/// A sample's value, if it is YAML.
pub(crate) fn decode(sample: &Sample) -> Result<Value, String> {
    if sample.encoding != YAML {
        return Err(format!("encoding `{}` isn't YAML", sample.encoding));
    }
    spirisynq_yaml::parse_bytes(&sample.payload.bytes()).map_err(|e| e.to_string())
}

pub(crate) fn map_get<'a>(map: &'a [(Value, Value)], name: &str) -> Option<&'a Value> {
    map.iter()
        .find_map(|(k, v)| matches!(k, Value::String(s) if s == name).then_some(v))
}

fn string(map: &[(Value, Value)], name: &str) -> Option<String> {
    match map_get(map, name) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// An error reply's payload: `{type: <exception type>, message: <text>}`.
pub(crate) fn error_sample(kind: &str, message: &str) -> Sample {
    let value = Value::Map(vec![
        ("type".into(), kind.into()),
        ("message".into(), message.into()),
    ]);
    yaml_sample(&value).expect("strings always encode")
}

/// Read an error reply. One that isn't in the usual form is passed on as its text, as an
/// `RpcError`.
pub(crate) fn read_error(sample: &Sample) -> ReplyError {
    if let Ok(Value::Map(map)) = decode(sample)
        && let (Some(kind), Some(message)) = (string(&map, "type"), string(&map, "message"))
    {
        return ReplyError::Remote { kind, message };
    }
    ReplyError::Remote {
        kind: "RpcError".into(),
        message: String::from_utf8_lossy(&sample.payload.bytes()).into_owned(),
    }
}

/// `sr_metadata`'s reply.
pub(crate) fn metadata_value(topic: &str, owner: &Zid, id: &TypeId, bases: &[TypeId]) -> Value {
    Value::Map(vec![
        ("topic".into(), topic.into()),
        ("owner".into(), owner.0.as_str().into()),
        ("type".into(), id.as_str().into()),
        (
            "bases".into(),
            Value::Seq(bases.iter().map(|b| b.as_str().into()).collect()),
        ),
    ])
}

pub(crate) fn read_metadata(value: &Value) -> Option<Metadata> {
    let Value::Map(map) = value else { return None };
    let type_id = string(map, "type")?.parse().ok()?;
    let Some(Value::Seq(bases)) = map_get(map, "bases") else { return None };
    let bases = bases
        .iter()
        .map(|b| match b {
            Value::String(s) => s.parse().ok(),
            _ => None,
        })
        .collect::<Option<Vec<TypeId>>>()?;
    Some(Metadata {
        topic: string(map, "topic")?,
        owner: Zid(string(map, "owner")?),
        type_id,
        bases,
    })
}

/// The selector parameters that ask an owner's state fetch for one field only.
pub(crate) fn field_parameters(path: &str) -> String {
    format!("field={path}")
}

/// The selector parameters that tell an owner what type the fetcher wants its state for. An owner
/// of another type answers with an error instead of its values.
pub(crate) fn rehydrate_parameters(id: &str) -> String {
    format!("type={id}")
}

/// The type a state fetch asks for, if it asks for one.
pub(crate) fn type_parameter(parameters: &str) -> Option<String> {
    let mut found = parameters
        .split(';')
        .filter_map(|p| p.strip_prefix("type="));
    found.next().map(str::to_owned)
}

/// Whether this owner answers what was asked for: it is that type, or derives from it.
pub(crate) fn serves(id: &TypeId, bases: &[TypeId], asked: &str) -> bool {
    id.as_str() == asked || bases.iter().any(|b| b.as_str() == asked)
}

/// The types an owner serves, as one string for a message that names them.
pub(crate) fn served_ids(id: &TypeId, bases: &[TypeId]) -> String {
    std::iter::once(id.as_str())
        .chain(bases.iter().map(|b| b.as_str()))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// The one field a state fetch asks for, if it asks for one.
pub(crate) fn field_parameter(parameters: &str) -> Option<String> {
    let mut found = parameters
        .split(';')
        .filter_map(|p| p.strip_prefix("field="));
    found.next().map(str::to_owned)
}
