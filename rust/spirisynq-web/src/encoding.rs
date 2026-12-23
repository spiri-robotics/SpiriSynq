//! Encodings as main zenoh writes them: a well-known id, with an optional schema after `;`, or a
//! custom encoding (id `0xFFFF`) whose whole text is the schema.

use zenoh_proto::fields::Encoding;

/// zenoh's well-known encodings, by id.
const KNOWN: [&str; 53] = [
    "zenoh/bytes",
    "zenoh/string",
    "zenoh/serialized",
    "application/octet-stream",
    "text/plain",
    "application/json",
    "text/json",
    "application/cdr",
    "application/cbor",
    "application/yaml",
    "text/yaml",
    "text/json5",
    "application/python-serialized-object",
    "application/protobuf",
    "application/java-serialized-object",
    "application/openmetrics-text",
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/bmp",
    "image/webp",
    "application/xml",
    "application/x-www-form-urlencoded",
    "text/html",
    "text/xml",
    "text/css",
    "text/javascript",
    "text/markdown",
    "text/csv",
    "application/sql",
    "application/coap-payload",
    "application/json-patch+json",
    "application/json-seq",
    "application/jsonpath",
    "application/jwt",
    "application/mp4",
    "application/soap+xml",
    "application/yang",
    "audio/aac",
    "audio/flac",
    "audio/mp4",
    "audio/ogg",
    "audio/vorbis",
    "video/h261",
    "video/h263",
    "video/h264",
    "video/h265",
    "video/h266",
    "video/mp4",
    "video/ogg",
    "video/raw",
    "video/vp8",
    "video/vp9",
];

const CUSTOM: u16 = 0xFFFF;

/// An encoding on the wire, owning its schema.
pub struct Wire {
    id: u16,
    schema: Option<Vec<u8>>,
}

impl Wire {
    pub fn as_encoding(&self) -> Encoding<'_> {
        Encoding {
            id: self.id,
            schema: self.schema.as_deref(),
        }
    }
}

/// `text` as zenoh writes it on the wire. The empty encoding is zenoh's default, bytes.
pub fn to_wire(text: &str) -> Wire {
    if text.is_empty() {
        return Wire {
            id: 0,
            schema: None,
        };
    }
    let (name, schema) = text.split_once(';').unwrap_or((text, ""));
    match KNOWN.iter().position(|k| *k == name) {
        Some(id) => Wire {
            id: id as u16,
            schema: (!schema.is_empty()).then(|| schema.as_bytes().to_vec()),
        },
        None => Wire {
            id: CUSTOM,
            schema: Some(text.as_bytes().to_vec()),
        },
    }
}

/// An encoding on the wire as main zenoh writes it as text.
pub fn from_wire(encoding: &Encoding<'_>) -> String {
    let schema = encoding
        .schema
        .map(|s| String::from_utf8_lossy(s).into_owned());
    match (KNOWN.get(encoding.id as usize), encoding.id, schema) {
        (_, CUSTOM, Some(s)) => s,
        (_, CUSTOM, None) => String::new(),
        (Some(name), _, None) => (*name).to_string(),
        (Some(name), _, Some(s)) => format!("{name};{s}"),
        (None, id, None) => format!("unknown({id})"),
        (None, id, Some(s)) => format!("unknown({id});{s}"),
    }
}
