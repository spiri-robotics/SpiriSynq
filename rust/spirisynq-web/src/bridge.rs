//! The runtime as the browser binding sees it: values and notices as JSON text, objects and
//! requests as numbers, batches as bytes. The wasm-bindgen layer only passes these through, so
//! everything here runs, and is tested, natively too.
//!
//! Values cross as code sees them (see `spirisynq_core::to_json`): `{"value": <JSON>,
//! "marks": {"bytes": [...], "int_keys": [...]}}`, marks left out when there are none. Bytes are
//! base64 where they're marked; JavaScript makes them `Uint8Array`s. Values coming in are read
//! guided by their schema, so `3` is a float where the schema says `number`.
//!
//! Times are milliseconds on the caller's clock (`performance.now()`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value as Json, json};
use spirisynq_core::{
    CallOptions, Data, FieldOptions, Notice, ObjectId, ObjectOptions, Origin, Priority, Qos,
    QosOverride, QueryId, ReplyError, RequestEnd, RequestId, Sample, from_json, to_json,
};
use spirisynq_schema::{TypeId, TypeSchema};
use spirisynq_yaml::Value;

use crate::runtime::Runtime;

fn ms(now: f64) -> Duration {
    Duration::from_secs_f64(now.max(0.0) / 1000.0)
}

fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// A value as `{"value", "marks"}`.
fn wrap(value: &Value) -> Result<Json, String> {
    let (json, marks) = to_json(value)?;
    let mut out = Map::new();
    out.insert("value".into(), json);
    if let Some(marks) = marks {
        out.insert("marks".into(), marks);
    }
    Ok(Json::Object(out))
}

/// A `{"value", "marks"}` read against `schema`.
fn unwrap(text: &str, schema: &Value, type_schema: &TypeSchema) -> Result<Value, String> {
    let mut wrapped: Json = serde_json::from_str(text).map_err(fail)?;
    let value = wrapped
        .get_mut("value")
        .map(Json::take)
        .unwrap_or(Json::Null);
    let marks = wrapped.get_mut("marks").map(Json::take);
    from_json(value, marks, schema, type_schema)
}

/// Plain JSON as a value, with no schema to guide it: a schema itself, or options.
pub fn json_value(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Json::String(s) => Value::String(s.clone()),
        Json::Array(items) => Value::Seq(items.iter().map(json_value).collect()),
        Json::Object(map) => Value::Map(
            map.iter()
                .map(|(k, v)| (Value::String(k.clone()), json_value(v)))
                .collect(),
        ),
    }
}

/// A JSON scalar as the text a key template wants: `12` not `"12"`, and no quotes of their own.
fn json_text(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A type schema with nothing in it, for a value only its own marks guide: `Reply.encode`'s.
fn any_type() -> Result<TypeSchema, String> {
    TypeSchema::from_value(json_value(&json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        "$id": "urn:uuid:00000000-0000-4000-8000-000000000000:1",
        "properties": {},
    })))
    .map_err(fail)
}

fn sample_json(sample: &Sample) -> Json {
    let mut out = json!({
        "payload": BASE64.encode(sample.payload.bytes()),
        "encoding": sample.encoding,
    });
    if let Some(a) = &sample.attachment {
        out["attachment"] = Json::String(BASE64.encode(a.bytes()));
    }
    out
}

fn data_json(data: &Data) -> Result<Json, String> {
    match data {
        Data::Value(v) => wrap(v),
        Data::Raw(sample) => Ok(json!({ "raw": sample_json(sample) })),
    }
}

const PRIORITIES: [(&str, Priority); 7] = [
    ("real_time", Priority::RealTime),
    ("interactive_high", Priority::InteractiveHigh),
    ("interactive_low", Priority::InteractiveLow),
    ("data_high", Priority::DataHigh),
    ("data", Priority::Data),
    ("data_low", Priority::DataLow),
    ("background", Priority::Background),
];

/// The QoS priority a binding named, or an error naming what isn't one.
fn priority_of(name: &str) -> Result<Priority, String> {
    PRIORITIES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, p)| *p)
        .ok_or_else(|| format!("no priority `{name}`"))
}

/// Object options from JSON: `{"fields": {path: {"priority", "reliable", "ignoreIncoming",
/// "lazy", "raw"}}, "rawMethods": [...], "rehydrate": bool}`, everything optional.
fn object_options(text: &str) -> Result<ObjectOptions, String> {
    let json: Json = serde_json::from_str(text).map_err(fail)?;
    let mut options = ObjectOptions::default();
    if let Some(Json::Object(fields)) = json.get("fields") {
        for (path, f) in fields {
            let priority = match f.get("priority").and_then(Json::as_str) {
                None => Priority::default(),
                Some(name) => priority_of(name)?,
            };
            let flag = |name| f.get(name).and_then(Json::as_bool).unwrap_or(false);
            let field = FieldOptions {
                qos: Qos {
                    priority,
                    reliable: flag("reliable"),
                },
                ignore_incoming: flag("ignoreIncoming"),
                lazy: flag("lazy"),
                raw: flag("raw"),
            };
            options.fields.push((path.clone(), field));
        }
    }
    if let Some(Json::Array(methods)) = json.get("rawMethods") {
        options.raw_methods = methods
            .iter()
            .filter_map(|m| m.as_str().map(String::from))
            .collect();
    }
    if let Some(rehydrate) = json.get("rehydrate").and_then(Json::as_bool) {
        options.rehydrate = rehydrate;
    }
    Ok(options)
}

/// Handles: numbers for the binding, standing for the core's ids.
struct Handles<T> {
    by_number: HashMap<u32, T>,
    by_id: HashMap<T, u32>,
    next: u32,
}

impl<T: Copy + Eq + std::hash::Hash> Handles<T> {
    fn new() -> Self {
        Handles {
            by_number: HashMap::new(),
            by_id: HashMap::new(),
            next: 0,
        }
    }

    fn number(&mut self, id: T) -> u32 {
        if let Some(n) = self.by_id.get(&id) {
            return *n;
        }
        self.next += 1;
        self.by_number.insert(self.next, id);
        self.by_id.insert(id, self.next);
        self.next
    }

    fn id(&self, n: u32) -> Result<T, String> {
        self.by_number
            .get(&n)
            .copied()
            .ok_or_else(|| format!("no handle {n}"))
    }

    fn forget(&mut self, n: u32) {
        if let Some(id) = self.by_number.remove(&n) {
            self.by_id.remove(&id);
        }
    }
}

/// The runtime for the browser binding.
pub struct Bridge {
    runtime: Runtime,
    types: Vec<Arc<TypeSchema>>,
    objects: Handles<ObjectId>,
    requests: Handles<RequestId>,
    /// Calls that arrived, by query: the object and method, to read replies against.
    calls: HashMap<u64, (ObjectId, String)>,
}

impl Bridge {
    /// A bridge whose session id is `zid` (16 random bytes) and whose link starts with
    /// sequence number `sn`.
    pub fn new(zid: &[u8], sn: u32, now: f64) -> Result<Bridge, String> {
        let zid: [u8; 16] = zid.try_into().map_err(|_| "a session id is 16 bytes")?;
        Ok(Bridge {
            runtime: Runtime::new(zid, sn, ms(now)),
            types: Vec::new(),
            objects: Handles::new(),
            requests: Handles::new(),
            calls: HashMap::new(),
        })
    }

    pub fn zid(&self) -> String {
        self.runtime.core().zid().0.clone()
    }

    pub fn connected(&self) -> bool {
        self.runtime.is_connected()
    }

    /// Why the link closed, if it has.
    pub fn closed(&self) -> Option<String> {
        self.runtime.closed().map(|why| format!("{why:?}"))
    }

    pub fn receive(&mut self, batch: &[u8], now: f64) {
        self.runtime.receive(batch, ms(now));
    }

    pub fn tick(&mut self, now: f64) {
        self.runtime.tick(ms(now));
    }

    /// When to call [`Bridge::tick`] next, in milliseconds.
    pub fn next_deadline(&self) -> f64 {
        self.runtime.next_deadline().as_secs_f64() * 1000.0
    }

    pub fn close(&mut self, now: f64) {
        self.runtime.close(ms(now));
    }

    pub fn poll_output(&mut self) -> Option<Vec<u8>> {
        self.runtime.poll_output()
    }

    /// Register a type by its schema, as JSON; its handle.
    pub fn add_type(&mut self, schema: &str) -> Result<u32, String> {
        let json: Json = serde_json::from_str(schema).map_err(fail)?;
        let schema = TypeSchema::from_value(json_value(&json)).map_err(fail)?;
        self.types.push(Arc::new(schema));
        Ok(self.types.len() as u32)
    }

    fn schema(&self, handle: u32) -> Result<Arc<TypeSchema>, String> {
        let index = (handle as usize).checked_sub(1);
        index
            .and_then(|i| self.types.get(i))
            .cloned()
            .ok_or_else(|| format!("no type {handle}"))
    }

    pub fn create_owner(
        &mut self,
        topic: &str,
        type_: u32,
        options: &str,
        now: f64,
    ) -> Result<u32, String> {
        let (schema, options) = (self.schema(type_)?, object_options(options)?);
        let id = self
            .runtime
            .with(ms(now), |s| s.create_owner(topic, schema, options))
            .map_err(fail)?;
        Ok(self.objects.number(id))
    }

    pub fn create_mirror(
        &mut self,
        topic: &str,
        type_: u32,
        options: &str,
        now: f64,
    ) -> Result<u32, String> {
        let (schema, options) = (self.schema(type_)?, object_options(options)?);
        let id = self
            .runtime
            .with(ms(now), |s| s.create_mirror(topic, schema, options))
            .map_err(fail)?;
        Ok(self.objects.number(id))
    }

    pub fn close_object(&mut self, object: u32, now: f64) -> Result<(), String> {
        let id = self.objects.id(object)?;
        self.runtime.with(ms(now), |s| s.close(id)).map_err(fail)?;
        self.objects.forget(object);
        Ok(())
    }

    fn field_schema(
        &self,
        object: ObjectId,
        path: &str,
    ) -> Result<(Value, Arc<TypeSchema>), String> {
        let schema = self.runtime.core().schema(object).map_err(fail)?.clone();
        let field = schema
            .field(path)
            .ok_or_else(|| format!("no field `{path}`"))?
            .schema
            .clone();
        Ok((field, schema))
    }

    /// Set a field: on an owner it publishes, on a mirror it writes to the owner. Whether it
    /// changed.
    pub fn set_field(
        &mut self,
        object: u32,
        path: &str,
        value: &str,
        now: f64,
    ) -> Result<bool, String> {
        let id = self.objects.id(object)?;
        let (field, schema) = self.field_schema(id, path)?;
        let value = unwrap(value, &field, &schema)?;
        self.runtime
            .with(ms(now), |s| s.set_field(id, path, value))
            .map_err(fail)
    }

    /// Apply a value on a mirror, without publishing it.
    pub fn set_field_local(
        &mut self,
        object: u32,
        path: &str,
        value: &str,
        now: f64,
    ) -> Result<bool, String> {
        let id = self.objects.id(object)?;
        let (field, schema) = self.field_schema(id, path)?;
        let value = unwrap(value, &field, &schema)?;
        self.runtime
            .with(ms(now), |s| s.set_field_local(id, path, value))
            .map_err(fail)
    }

    /// Send a raw sample on a field with its own encoding. `priority` and `reliable` override the
    /// field's QoS for this sample alone; left out, the field's settings stand. The arguments are
    /// flat because wasm-bindgen passes each one across on its own.
    #[allow(clippy::too_many_arguments)]
    pub fn send_raw(
        &mut self,
        object: u32,
        path: &str,
        payload: &[u8],
        encoding: &str,
        attachment: Option<Vec<u8>>,
        priority: Option<&str>,
        reliable: Option<bool>,
        now: f64,
    ) -> Result<(), String> {
        let id = self.objects.id(object)?;
        let sample = Sample {
            payload: payload.to_vec().into(),
            encoding: encoding.to_string(),
            attachment: attachment.map(Into::into),
        };
        let over = QosOverride {
            priority: priority.map(priority_of).transpose()?,
            reliable,
        };
        self.runtime
            .with(ms(now), |s| s.send_raw_with(id, path, sample, over))
            .map_err(fail)
    }

    /// Send a field's value written the usual way (YAML), as a field hook's `send_value` does: the
    /// bytes an ordinary write would send, with this sample's own attachment and QoS. A hooked
    /// field keeps no value of its own: what goes out is what its hook sent.
    #[allow(clippy::too_many_arguments)]
    pub fn send_value(
        &mut self,
        object: u32,
        path: &str,
        value: &str,
        attachment: Option<Vec<u8>>,
        priority: Option<&str>,
        reliable: Option<bool>,
        now: f64,
    ) -> Result<(), String> {
        let id = self.objects.id(object)?;
        let (field, schema) = self.field_schema(id, path)?;
        let value = unwrap(value, &field, &schema)?;
        let mut sample = spirisynq_core::wire::yaml_sample(&value).map_err(fail)?;
        sample.attachment = attachment.map(Into::into);
        let over = QosOverride {
            priority: priority.map(priority_of).transpose()?,
            reliable,
        };
        self.runtime
            .with(ms(now), |s| s.send_raw_with(id, path, sample, over))
            .map_err(fail)
    }

    /// Read a payload written the usual way (YAML): the value as `{"value", "marks"}`, as an
    /// incoming one comes. A binding's `after_receive` calls this for a sample it wants decoded
    /// the usual way rather than read as bytes.
    pub fn yaml_decode(&self, payload: &[u8]) -> Result<String, String> {
        spirisynq_yaml::parse_bytes(payload)
            .map_err(fail)
            .and_then(|value| wrap(&value).map(|json| json.to_string()))
    }

    /// A field's value, as `{"value", "marks"}`, or `null` if it has none.
    pub fn field(&self, object: u32, path: &str) -> Result<String, String> {
        let id = self.objects.id(object)?;
        match self.runtime.core().field(id, path).map_err(fail)? {
            Some(value) => Ok(wrap(value)?.to_string()),
            None => Ok("null".into()),
        }
    }

    pub fn alive(&self, object: u32) -> Result<bool, String> {
        self.runtime
            .core()
            .alive(self.objects.id(object)?)
            .map_err(fail)
    }

    pub fn has_listeners(&self, object: u32, path: Option<&str>) -> Result<bool, String> {
        self.runtime
            .core()
            .has_listeners(self.objects.id(object)?, path)
            .map_err(fail)
    }

    pub fn subscribe(&mut self, object: u32, path: &str, now: f64) -> Result<bool, String> {
        let id = self.objects.id(object)?;
        self.runtime
            .with(ms(now), |s| s.subscribe(id, path))
            .map_err(fail)
    }

    pub fn unsubscribe(&mut self, object: u32, path: &str, now: f64) -> Result<bool, String> {
        let id = self.objects.id(object)?;
        self.runtime
            .with(ms(now), |s| s.unsubscribe(id, path))
            .map_err(fail)
    }

    pub fn rehydrate(&mut self, object: u32, now: f64) -> Result<(), String> {
        let id = self.objects.id(object)?;
        self.runtime
            .with(ms(now), |s| s.rehydrate(id))
            .map_err(fail)
    }

    /// Call a remote method with `args`, `{"value": {name: value}, "marks"}`. Options:
    /// `{"timeout": ms, "parameters": "..."}`. The request's handle.
    pub fn call(
        &mut self,
        object: u32,
        method: &str,
        args: &str,
        options: &str,
        now: f64,
    ) -> Result<u32, String> {
        let id = self.objects.id(object)?;
        let schema = self.runtime.core().schema(id).map_err(fail)?.clone();
        let params = schema
            .method(method)
            .ok_or_else(|| format!("no remote method `{method}`"))?
            .parameters
            .clone();
        let args = match unwrap(args, &params, &schema)? {
            Value::Map(entries) => entries,
            Value::Null => Vec::new(),
            _ => return Err("a call's arguments are a mapping by name".into()),
        };
        let args = args
            .into_iter()
            .map(|(k, v)| match k {
                Value::String(k) => Ok((k, v)),
                _ => Err("argument names are strings".to_string()),
            })
            .collect::<Result<Vec<_>, String>>()?;
        let options: Json = serde_json::from_str(options).map_err(fail)?;
        let options = CallOptions {
            timeout_ms: options
                .get("timeout")
                .and_then(Json::as_f64)
                .map(|t| t as u64),
            parameters: options
                .get("parameters")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string(),
            raw_replies: options.get("raw").and_then(Json::as_bool).unwrap_or(false),
        };
        let request = self
            .runtime
            .with(ms(now), |s| s.call(id, method, args, options))
            .map_err(fail)?;
        Ok(self.requests.number(request))
    }

    /// Call a remote method with a sample of your own instead of encoded arguments: what a caller's
    /// `beforeCall` does. `key_args` fills the method's key template, as `{"path": "logs/a.txt"}`.
    /// The same `options` as [`call`](Self::call): `timeout`, `parameters` and `raw` (whether
    /// replies come back as samples).
    #[allow(clippy::too_many_arguments)]
    pub fn call_raw(
        &mut self,
        object: u32,
        method: &str,
        key_args: &str,
        payload: &[u8],
        encoding: &str,
        attachment: Option<Vec<u8>>,
        options: &str,
        now: f64,
    ) -> Result<u32, String> {
        let id = self.objects.id(object)?;
        let given: Json = serde_json::from_str(key_args).map_err(fail)?;
        let given = given
            .as_object()
            .ok_or("a call's key arguments are a mapping by name")?;
        let args = given
            .iter()
            .map(|(k, v)| Ok((k.as_str(), json_text(v))))
            .collect::<Result<Vec<(&str, String)>, String>>()?;
        let args = args
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect::<Vec<_>>();
        let sample = Sample {
            payload: payload.to_vec().into(),
            encoding: encoding.to_string(),
            attachment: attachment.map(Into::into),
        };
        let options: Json = serde_json::from_str(options).map_err(fail)?;
        let options = CallOptions {
            timeout_ms: options
                .get("timeout")
                .and_then(Json::as_f64)
                .map(|t| t as u64),
            parameters: options
                .get("parameters")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string(),
            raw_replies: true,
        };
        let request = self
            .runtime
            .with(ms(now), |s| {
                s.call_raw(id, method, &args, Some(sample), options)
            })
            .map_err(fail)?;
        Ok(self.requests.number(request))
    }

    /// Write a value the usual way (YAML), as a raw method's `Reply.encode` does: the bytes, with no
    /// schema to guide them. The value is given as everywhere else, as `{"value", "marks"}`.
    pub fn yaml_encode(&self, value: &str) -> Result<Vec<u8>, String> {
        unwrap(value, &Value::Map(Vec::new()), &any_type()?)
            .and_then(|value| spirisynq_core::wire::yaml_sample(&value).map_err(fail))
            .map(|sample| sample.payload.bytes().to_vec())
    }

    /// Reply to a call with a sample as it is: a raw method's own bytes, encoding and attachment.
    pub fn reply_raw(
        &mut self,
        query: f64,
        payload: &[u8],
        encoding: &str,
        attachment: Option<Vec<u8>>,
        now: f64,
    ) -> Result<(), String> {
        let q = query as u64;
        self.calls.get(&q).ok_or("no such call")?;
        let sample = Sample {
            payload: payload.to_vec().into(),
            encoding: encoding.to_string(),
            attachment: attachment.map(Into::into),
        };
        self.runtime
            .with(ms(now), |s| s.reply_raw(QueryId(q), sample))
            .map_err(fail)
    }

    /// Reply to a call with a value, `{"value", "marks"}`, read against the method's `returns`.
    pub fn reply(&mut self, query: f64, value: &str, now: f64) -> Result<(), String> {
        let q = query as u64;
        let (object, method) = self.calls.get(&q).cloned().ok_or("no such call")?;
        let schema = self.runtime.core().schema(object).map_err(fail)?.clone();
        let returns = schema
            .method(&method)
            .expect("a method that was called")
            .returns
            .clone();
        let value = unwrap(value, &returns, &schema)?;
        self.runtime
            .with(ms(now), |s| s.reply(QueryId(q), &value))
            .map_err(fail)
    }

    /// End a call's answer.
    pub fn finish(&mut self, query: f64, now: f64) -> Result<(), String> {
        let q = query as u64;
        self.calls.remove(&q);
        self.runtime
            .with(ms(now), |s| s.finish(QueryId(q)))
            .map_err(fail)
    }

    /// End a call with an error.
    pub fn reply_error(
        &mut self,
        query: f64,
        kind: &str,
        message: &str,
        now: f64,
    ) -> Result<(), String> {
        let q = query as u64;
        self.calls.remove(&q);
        self.runtime
            .with(ms(now), |s| s.reply_error(QueryId(q), kind, message))
            .map_err(fail)
    }

    /// Ask every object (under `prefix`, of type `type_id`) for its metadata.
    pub fn discover(
        &mut self,
        prefix: Option<&str>,
        type_id: Option<&str>,
        now: f64,
    ) -> Result<u32, String> {
        let type_id: Option<TypeId> = type_id.map(str::parse).transpose().map_err(fail)?;
        let request = self
            .runtime
            .with(ms(now), |s| s.discover(prefix, type_id.as_ref()))
            .map_err(fail)?;
        Ok(self.requests.number(request))
    }

    /// Fetch the schema the object at `topic` serves.
    pub fn fetch_schema(&mut self, topic: &str, now: f64) -> Result<u32, String> {
        let request = self
            .runtime
            .with(ms(now), |s| s.fetch_schema(topic))
            .map_err(fail)?;
        Ok(self.requests.number(request))
    }

    /// The next notice, as JSON: `{"kind": ...}` and what it carries.
    pub fn poll_notice(&mut self) -> Option<String> {
        self.runtime
            .poll_notice()
            .map(|n| self.notice(n).to_string())
    }

    fn object(&mut self, id: ObjectId) -> u32 {
        self.objects.number(id)
    }

    /// A core notice as the JSON a page reads. Every notice arrives: one the page can use no
    /// answer with is reported as bad data instead of going quiet.
    fn notice(&mut self, notice: Notice) -> Json {
        match notice {
            Notice::Incoming {
                object,
                path,
                data,
                origin,
            } => {
                let origin = match origin {
                    Origin::Owner => "owner",
                    Origin::Write => "write",
                    Origin::Rehydrate => "rehydrate",
                };
                let mut out = json!({ "kind": "incoming", "object": self.object(object), "path": path, "origin": origin });
                match data_json(&data) {
                    // A value always renders as an object: `{"value": ...}` with `marks` beside
                    // it, or `{"raw": {...}}`.
                    Ok(data) => out.as_object_mut().expect("an object").extend(
                        data.as_object()
                            .expect("a value renders as an object")
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone())),
                    ),
                    Err(reason) => {
                        return json!({ "kind": "badData", "object": self.object(object), "path": path, "reason": reason });
                    }
                }
                out
            }
            Notice::BadData {
                object,
                path,
                reason,
            } => {
                json!({ "kind": "badData", "object": self.object(object), "path": path, "reason": reason })
            }
            Notice::Rehydrated { object, complete } => {
                json!({ "kind": "rehydrated", "object": self.object(object), "complete": complete })
            }
            Notice::Alive { object, alive } => {
                json!({ "kind": "alive", "object": self.object(object), "alive": alive })
            }
            Notice::Listeners {
                object,
                path,
                listening,
            } => {
                json!({ "kind": "listeners", "object": self.object(object), "path": path, "listening": listening })
            }
            Notice::Call(call) => {
                let mut out = json!({
                    "kind": "call",
                    "query": call.query.0,
                    "object": self.object(call.object),
                    "method": call.method,
                    "key": call.key,
                    "keyArgs": call.key_args.iter().map(|(k, v)| (k.clone(), Json::String(v.clone()))).collect::<Map<_, _>>(),
                    "parameters": call.parameters,
                });
                match wrap(&call.args) {
                    Ok(args) => out["args"] = args,
                    Err(why) => {
                        // The caller already got its BadData reply; the page learns the call's
                        // arguments had no JSON form rather than hearing nothing.
                        let _ = self.runtime.with(Duration::ZERO, |s| {
                            s.reply_error(call.query, "BadData", &why)
                        });
                        return json!({ "kind": "badData", "object": self.object(call.object), "path": call.key, "reason": why });
                    }
                }
                if let Some(payload) = &call.payload {
                    out["payload"] = sample_json(payload);
                }
                self.calls.insert(call.query.0, (call.object, call.method));
                out
            }
            Notice::Reply { request, result } => {
                let mut out = json!({ "kind": "reply", "request": self.requests.number(request) });
                match result.map(|d| data_json(&d)) {
                    Ok(Ok(data)) => out["ok"] = data,
                    Ok(Err(why)) | Err(ReplyError::Undecodable(why)) => {
                        out["error"] = json!({ "kind": "Undecodable", "message": why });
                    }
                    Err(ReplyError::Remote { kind, message }) => {
                        out["error"] = json!({ "kind": kind, "message": message });
                    }
                }
                out
            }
            Notice::Discovered { request, metadata } => json!({
                "kind": "discovered",
                "request": self.requests.number(request),
                "topic": metadata.topic,
                "owner": metadata.owner.0,
                "type": metadata.type_id.to_string(),
                "bases": metadata.bases.iter().map(ToString::to_string).collect::<Vec<_>>(),
            }),
            Notice::Schema { request, result } => {
                let mut out = json!({ "kind": "schema", "request": self.requests.number(request) });
                match result {
                    Ok(schema) => match to_json(&schema) {
                        Ok((schema, _)) => out["schema"] = schema,
                        Err(why) => out["error"] = json!({ "kind": "Undecodable", "message": why }),
                    },
                    Err(e) => {
                        let (kind, message) = e.parts();
                        out["error"] = json!({ "kind": kind, "message": message });
                    }
                }
                out
            }
            Notice::RequestEnded { request, end } => {
                let end = match end {
                    RequestEnd::Done => "done",
                    RequestEnd::Failed => "failed",
                    RequestEnd::CutShort => "cutShort",
                };
                let number = self.requests.number(request);
                self.requests.forget(number);
                json!({ "kind": "ended", "request": number, "end": end })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spirisynq_core::{IncomingCall, Metadata, Notice, ObjectId, Origin, RequestEnd, Zid};

    const SCHEMA: &str = r#"{
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "x-spirisynq-schema": 3,
        "$id": "urn:pypi:spiri-robot:1.0:spirirobot.Battery",
        "properties": {
            "voltage": {"type": "number"},
            "image": {"type": "string", "x-yaml-tag": "!!binary"},
            "@video": {"type": "string", "x-yaml-tag": "!!binary"}
        },
        "x-remote-methods": {
            "set_limit": {
                "parameters": {"type": "object", "properties": {"percent": {"type": "integer"}}},
                "returns": {"type": "integer"}
            },
            "write": {
                "x-key": "write/data/{path}",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}},
                "returns": {}
            }
        }
    }"#;

    fn yaml(text: &str) -> Value {
        spirisynq_yaml::parse(text).expect("the test's YAML parses")
    }

    /// A bridge on a session id of its own, never connected: enough to read what it makes.
    fn bridge() -> Bridge {
        Bridge::new(&[7u8; 16], 0, -5.0).expect("a bridge starts")
    }

    /// A bridge with `SCHEMA` registered and one owner open: the binding's handle for it, and
    /// the core's own id.
    fn bridge_with_object() -> (Bridge, u32, ObjectId) {
        let mut bridge = bridge();
        let type_ = bridge.add_type(SCHEMA).expect("the schema is read");
        let schema = bridge.schema(type_).expect("the handle stands");
        let id = bridge
            .runtime
            .with(Duration::ZERO, |s| {
                s.create_owner("robot/battery", schema, ObjectOptions::default())
            })
            .expect("an owner opens");
        let handle = bridge.objects.number(id);
        (bridge, handle, id)
    }

    /// A value JSON can't hold: NaN has no form.
    fn unencodable() -> Value {
        Value::Map(vec![(
            Value::String("voltage".into()),
            Value::Float(f64::NAN),
        )])
    }

    #[test]
    fn a_session_id_is_sixteen_bytes() {
        let why = Bridge::new(&[0u8; 4], 0, 0.0).err();
        assert_eq!(why.as_deref(), Some("a session id is 16 bytes"));
    }

    #[test]
    fn json_value_reads_every_kind() {
        let json =
            json!({"a": null, "b": true, "c": 3, "d": 1.5, "e": "s", "f": [1, "x"], "g": {}});
        assert_eq!(
            json_value(&json),
            yaml("{a: null, b: true, c: 3, d: 1.5, e: s, f: [1, x], g: {}}")
        );
    }

    #[test]
    fn closing_an_object_forgets_its_handle() {
        let (mut bridge, handle, _) = bridge_with_object();
        bridge.close_object(handle, 0.0).expect("the object closes");
        assert_eq!(
            bridge.close_object(handle, 0.0),
            Err(format!("no handle {handle}"))
        );
    }

    #[test]
    fn call_argument_names_are_strings() {
        let (mut bridge, object, _) = bridge_with_object();
        // A key marked as an integer (`"marks": {"int_keys": [["2"]]}`) is a number by the time
        // the call's arguments are read.
        let why = bridge
            .call(
                object,
                "set_limit",
                r#"{"value": {"2": 3}, "marks": {"int_keys": [["2"]]}}"#,
                "{}",
                0.0,
            )
            .expect_err("a number isn't an argument name");
        assert_eq!(why, "argument names are strings");
    }

    #[test]
    fn milliseconds_never_go_negative() {
        assert_eq!(ms(-1000.0), Duration::ZERO);
        assert_eq!(ms(250.0), Duration::from_secs_f64(0.25));
    }

    #[test]
    fn a_value_crosses_with_its_marks() {
        let mut bridge = bridge();
        let type_ = bridge.add_type(SCHEMA).expect("the schema is read");
        let schema = bridge.schema(type_).expect("the handle stands");
        let value = yaml("{image: !!binary \"AAEC\"}");
        let wrapped = wrap(&value).expect("bytes have a JSON form");
        assert_eq!(wrapped["marks"]["bytes"][0], json!(["image"]));
        let back =
            unwrap(&wrapped.to_string(), &yaml("{type: string}"), &schema).expect("it reads back");
        assert_eq!(back, value);
        // A `{"value"}` with no marks and no value at all is null.
        assert_eq!(unwrap("{}", &yaml("{}"), &schema), Ok(Value::Null));
    }

    #[test]
    fn a_sample_carries_its_attachment_when_it_has_one() {
        let plain = Sample::new(vec![1u8, 2], "image/png");
        let json = sample_json(&plain);
        assert_eq!(json["encoding"], "image/png");
        assert!(json.get("attachment").is_none());
        let with = Sample {
            attachment: Some(vec![9u8].into()),
            ..plain.clone()
        };
        assert_eq!(sample_json(&with)["attachment"], BASE64.encode([9u8]));
    }

    #[test]
    fn data_with_no_json_form_says_so() {
        let raw = Data::Raw(Sample::new(vec![3u8], "x/y"));
        assert_eq!(
            data_json(&raw).expect("raw crosses as it is")["raw"]["encoding"],
            "x/y"
        );
        let why = data_json(&Data::Value(unencodable())).expect_err("NaN has no JSON form");
        assert!(why.contains("has no JSON form"), "{why}");
    }

    #[test]
    fn object_options_read_every_key() {
        let options = object_options(
            r#"{"fields": {
                    "voltage": {"priority": "background", "reliable": true},
                    "image": {"ignoreIncoming": true, "lazy": true, "raw": true},
                    "plain": {}
                },
                "rawMethods": ["@video"],
                "rehydrate": false}"#,
        )
        .expect("the options are read");
        assert_eq!(options.fields.len(), 3);
        assert_eq!(
            options.fields[0].1.qos,
            Qos {
                priority: Priority::Background,
                reliable: true
            }
        );
        assert_eq!(
            options.fields[1].1,
            FieldOptions {
                qos: Qos::default(),
                ignore_incoming: true,
                lazy: true,
                raw: true,
            }
        );
        assert_eq!(options.raw_methods, vec!["@video".to_string()]);
        assert!(!options.rehydrate);

        // Every priority name reads, and a default one is left out.
        for (name, priority) in PRIORITIES {
            let options = object_options(&format!(
                r#"{{"fields": {{"v": {{"priority": "{name}"}}}}}}"#
            ))
            .expect("a real priority reads");
            assert_eq!(options.fields[0].1.qos.priority, priority);
        }
        assert_eq!(
            object_options(r#"{"fields": {"v": {"priority": "urgent"}}}"#),
            Err("no priority `urgent`".into())
        );
        // Something that isn't a mapping of fields is ignored, as an empty string of options is.
        assert_eq!(
            object_options(r#"{"fields": "voltage"}"#).expect("read"),
            ObjectOptions::default()
        );
        assert!(object_options("{").is_err());
    }

    #[test]
    fn a_raw_sample_can_carry_its_own_qos() {
        let (mut bridge, handle, _) = bridge_with_object();
        // Left out, the field's own settings stand.
        bridge
            .send_raw(handle, "voltage", b"a", "text/plain", None, None, None, 0.0)
            .expect("as the field has it");
        // A name that isn't a preset is refused before anything goes out.
        assert_eq!(
            bridge.send_raw(
                handle,
                "voltage",
                b"a",
                "text/plain",
                None,
                Some("urgent"),
                None,
                0.0
            ),
            Err("no priority `urgent`".into())
        );
        // Given, they apply to this sample alone.
        bridge
            .send_raw(
                handle,
                "voltage",
                b"b",
                "text/plain",
                None,
                Some("background"),
                Some(true),
                1.0,
            )
            .expect("this sample with other QoS");
    }

    #[test]
    fn a_field_value_can_be_sent_as_a_sample_of_its_own() {
        let (mut bridge, handle, _) = bridge_with_object();
        bridge
            .send_value(
                handle,
                "voltage",
                r#"{"value": 12.5}"#,
                Some(b"note".to_vec()),
                Some("background"),
                Some(true),
                0.0,
            )
            .expect("the hook's sample goes out");
        // A hooked field keeps its sample, not a value: `field` sees none, and the sample - with
        // this attachment - is what a new mirror is sent as the field's state.
        let kept: Json =
            serde_json::from_str(&bridge.field(handle, "voltage").expect("the owner has it"))
                .expect("the bridge answers with JSON");
        assert_eq!(kept["value"], json!(null));

        assert_eq!(
            bridge
                .send_value(9, "voltage", "{}", None, None, None, 0.0)
                .err(),
            Some("no handle 9".into())
        );
        assert_eq!(
            bridge
                .send_value(handle, "voltage", "{}", None, Some("urgent"), None, 0.0)
                .err(),
            Some("no priority `urgent`".into())
        );
    }

    #[test]
    fn a_payload_written_the_usual_way_decodes_to_a_value() {
        let bridge = bridge();
        let json = |text: String| -> Json {
            serde_json::from_str(&text).expect("the bridge answers with JSON")
        };
        assert_eq!(
            json(
                bridge
                    .yaml_decode(br#"{"voltage": 12.5}"#)
                    .expect("YAML reads")
            )["value"],
            json!({"voltage": 12.5})
        );
        // Bytes read back as text with their mark, so the binding's own reader takes them.
        assert_eq!(
            json(
                bridge
                    .yaml_decode("!!binary ag==".as_bytes())
                    .expect("it reads")
            )["value"],
            "ag=="
        );
        assert!(bridge.yaml_decode(b"{").is_err(), "not YAML at all");
    }

    #[test]
    fn a_value_written_the_usual_way_encodes_to_its_payload() {
        let bridge = bridge();
        // Encode, then read back: what `Reply.encode` and `reply.decode()` do as a pair.
        let bytes = bridge
            .yaml_encode(r#"{"value": {"taken_at": 12.5, "note": null}}"#)
            .expect("a value encodes");
        assert_eq!(bytes, b"taken_at: 12.5\nnote: null\n");

        // Marks travel with the value, as they do everywhere else: bytes stay bytes.
        let bytes = bridge
            .yaml_encode(r#"{"value": "ag==", "marks": {"bytes": [[]]}}"#)
            .expect("the marked value encodes");
        assert_eq!(bytes, b"!!binary \"ag==\"\n");
        assert!(bridge.yaml_encode("{").is_err(), "not JSON at all");
        assert!(
            bridge
                .yaml_encode(r#"{"value": 1, "marks": {"bytes": "x"}}"#)
                .is_err(),
            "a mark is a list of paths"
        );
    }

    #[test]
    fn a_raw_call_fills_its_key_template_with_text() {
        let (mut bridge, handle, _) = bridge_with_object();
        // A raw call needs no peer to answer it: what matters here is the key it asks for.
        assert!(
            bridge
                .call_raw(
                    handle,
                    "write",
                    r#"{"path": "logs/today.txt"}"#,
                    b"chunk",
                    "application/zlib",
                    Some(vec![7u8]),
                    r#"{"timeout": 100, "parameters": "a=1"}"#,
                    0.0,
                )
                .is_ok(),
            "the call goes out"
        );
        // A number crosses as the text of the key it fills.
        assert!(
            bridge
                .call_raw(
                    handle,
                    "write",
                    r#"{"path": 404}"#,
                    b"",
                    "zenoh/bytes",
                    None,
                    "{}",
                    0.0,
                )
                .is_ok(),
            "text either way"
        );
        assert!(
            bridge
                .call_raw(
                    handle,
                    "write",
                    r#"{"other": "x"}"#,
                    b"",
                    "zenoh/bytes",
                    None,
                    "{}",
                    0.0
                )
                .is_err(),
            "a placeholder nobody fills"
        );
        assert!(
            bridge
                .call_raw(handle, "nothing", "{}", b"", "zenoh/bytes", None, "{}", 0.0)
                .is_err(),
            "no such method"
        );
        assert!(
            bridge
                .call_raw(handle, "write", "[1]", b"", "zenoh/bytes", None, "{}", 0.0)
                .is_err(),
            "key arguments are a mapping"
        );
        assert!(
            bridge
                .call_raw(
                    handle,
                    "write",
                    "not json",
                    b"",
                    "zenoh/bytes",
                    None,
                    "{}",
                    0.0
                )
                .is_err(),
            "and JSON"
        );
        assert!(
            bridge
                .reply_raw(9_000.0, b"x", "text/plain", None, 0.0)
                .is_err(),
            "a reply answers a call the page has"
        );
    }

    #[test]
    fn handles_are_issued_once_and_forgotten() {
        let mut handles: Handles<u32> = Handles::new();
        assert_eq!(handles.number(5), 1);
        assert_eq!(handles.number(6), 2);
        assert_eq!(handles.number(5), 1);
        assert_eq!(handles.id(2), Ok(6));
        assert_eq!(handles.id(9), Err("no handle 9".into()));
        handles.forget(1);
        handles.forget(1);
        assert_eq!(handles.id(1), Err("no handle 1".into()));
    }

    #[test]
    fn type_handles_start_at_one() {
        let mut bridge = bridge();
        assert!(bridge.add_type("{").is_err(), "not JSON at all");
        assert!(bridge.add_type(r#"{"$id": 3}"#).is_err());
        assert_eq!(bridge.add_type(SCHEMA), Ok(1));
        assert!(bridge.schema(1).is_ok());
        assert_eq!(bridge.schema(0).err(), Some("no type 0".into()));
        assert_eq!(bridge.schema(2).err(), Some("no type 2".into()));
    }

    #[test]
    fn every_object_handle_is_checked() {
        let (mut bridge, object, _) = bridge_with_object();
        let missing = |why: Result<(), String>| assert_eq!(why.unwrap_err(), "no handle 9");
        missing(bridge.close_object(9, 0.0));
        missing(bridge.set_field(9, "voltage", "{}", 0.0).map(|_| ()));
        missing(bridge.set_field_local(9, "voltage", "{}", 0.0).map(|_| ()));
        missing(
            bridge
                .send_raw(9, "voltage", b"x", "text/plain", None, None, None, 0.0)
                .map(|_| ()),
        );
        missing(bridge.subscribe(9, "voltage", 0.0).map(|_| ()));
        missing(bridge.unsubscribe(9, "voltage", 0.0).map(|_| ()));
        missing(bridge.rehydrate(9, 0.0));
        assert!(bridge.field(9, "voltage").is_err());
        assert!(bridge.alive(9).is_err());
        assert!(bridge.has_listeners(9, None).is_err());
        assert!(bridge.call(9, "set_limit", "{}", "{}", 0.0).is_err());
        // And the paths that read a field or method of an object that is there.
        assert_eq!(
            bridge
                .set_field(object, "nope", "{\"value\": 1}", 0.0)
                .unwrap_err(),
            "no field `nope`"
        );
        assert_eq!(
            bridge.call(object, "nope", "{}", "{}", 0.0).unwrap_err(),
            "no remote method `nope`"
        );
    }

    #[test]
    fn a_call_is_answered_by_the_binding_or_refused() {
        let (mut bridge, object, _) = bridge_with_object();
        // Arguments are read against the method's parameters: `3` becomes a float where the
        // schema says so, and anything that isn't a mapping is refused.
        assert_eq!(
            bridge
                .call(object, "set_limit", r#"{"value": [1]}"#, "{}", 0.0)
                .unwrap_err(),
            "a call's arguments are a mapping by name"
        );
        let request = bridge
            .call(
                object,
                "set_limit",
                r#"{"value": {"percent": 80}}"#,
                r#"{"timeout": 500, "parameters": "&x=1"}"#,
                0.0,
            )
            .expect("the call goes out");
        assert_eq!(request, 1);
        assert!(
            bridge.call(object, "set_limit", "{}", "{", 0.0).is_err(),
            "options aren't JSON"
        );
        // A query the bridge never saw is refused by the bridge itself; `finish` and
        // `reply_error` pass it to the core, which refuses it too.
        assert_eq!(bridge.reply(9.0, "{}", 0.0).unwrap_err(), "no such call");
        assert!(
            bridge
                .finish(9.0, 0.0)
                .unwrap_err()
                .contains("incoming call")
        );
        assert!(
            bridge
                .reply_error(9.0, "ValueError", "no", 0.0)
                .unwrap_err()
                .contains("incoming call")
        );
    }

    #[test]
    fn an_owner_subscribes_and_rehydrates_nothing() {
        let (mut bridge, object, _) = bridge_with_object();
        assert!(
            bridge
                .subscribe(object, "voltage", 0.0)
                .unwrap_err()
                .contains("mirror")
        );
        assert!(
            bridge
                .unsubscribe(object, "voltage", 0.0)
                .unwrap_err()
                .contains("not subscribed")
        );
        assert!(
            bridge
                .rehydrate(object, 0.0)
                .unwrap_err()
                .contains("mirror")
        );
        // A mirror's field it has no value for reads as null.
        let mirror = bridge
            .create_mirror("nobody/battery", 1, "{}", 0.0)
            .expect("a mirror opens");
        assert_eq!(bridge.field(mirror, "voltage"), Ok("null".into()));
        assert!(!bridge.alive(mirror).expect("the mirror answers"));
    }

    #[test]
    fn notices_become_json() {
        let (mut bridge, _, object) = bridge_with_object();
        let request = bridge
            .runtime
            .with(Duration::ZERO, |s| s.discover(None, None))
            .expect("a query goes out");
        let sample = Sample {
            attachment: Some(vec![9u8].into()),
            ..Sample::new(vec![1u8], "image/png")
        };

        let cases: Vec<(Notice, Json)> = vec![
            (
                Notice::Incoming {
                    object,
                    path: "voltage".into(),
                    data: Data::Value(yaml("12.5")),
                    origin: Origin::Owner,
                },
                json!({"kind": "incoming", "object": 1, "path": "voltage", "origin": "owner", "value": 12.5}),
            ),
            (
                Notice::Incoming {
                    object,
                    path: "@video".into(),
                    data: Data::Raw(sample.clone()),
                    origin: Origin::Write,
                },
                json!({
                    "kind": "incoming", "object": 1, "path": "@video", "origin": "write",
                    "raw": {"payload": BASE64.encode([1u8]), "encoding": "image/png", "attachment": BASE64.encode([9u8])},
                }),
            ),
            (
                Notice::Incoming {
                    object,
                    path: "voltage".into(),
                    data: Data::Value(unencodable()),
                    origin: Origin::Owner,
                },
                json!({"kind": "badData", "object": 1, "path": "voltage", "reason": "NaN has no JSON form"}),
            ),
            (
                Notice::BadData {
                    object,
                    path: "voltage".into(),
                    reason: "not YAML".into(),
                },
                json!({"kind": "badData", "object": 1, "path": "voltage", "reason": "not YAML"}),
            ),
            (
                Notice::Rehydrated {
                    object,
                    complete: false,
                },
                json!({"kind": "rehydrated", "object": 1, "complete": false}),
            ),
            (
                Notice::Alive {
                    object,
                    alive: true,
                },
                json!({"kind": "alive", "object": 1, "alive": true}),
            ),
            (
                Notice::Listeners {
                    object,
                    path: "voltage".into(),
                    listening: false,
                },
                json!({"kind": "listeners", "object": 1, "path": "voltage", "listening": false}),
            ),
            (
                Notice::Reply {
                    request,
                    result: Ok(Data::Value(yaml("3"))),
                },
                json!({"kind": "reply", "request": 1, "ok": {"value": 3}}),
            ),
            (
                Notice::Reply {
                    request,
                    result: Ok(Data::Raw(sample.clone())),
                },
                json!({
                    "kind": "reply", "request": 1,
                    "ok": {"raw": {"payload": BASE64.encode([1u8]), "encoding": "image/png", "attachment": BASE64.encode([9u8])}},
                }),
            ),
            (
                Notice::Reply {
                    request,
                    result: Err(ReplyError::Undecodable("bad YAML".into())),
                },
                json!({"kind": "reply", "request": 1, "error": {"kind": "Undecodable", "message": "bad YAML"}}),
            ),
            (
                Notice::Reply {
                    request,
                    result: Err(ReplyError::Remote {
                        kind: "ValueError".into(),
                        message: "too high".into(),
                    }),
                },
                json!({"kind": "reply", "request": 1, "error": {"kind": "ValueError", "message": "too high"}}),
            ),
            (
                Notice::Discovered {
                    request,
                    metadata: Metadata {
                        topic: "robot/battery".into(),
                        owner: Zid("deadbeef".into()),
                        type_id: str::parse("urn:pypi:spiri-robot:1.0:spirirobot.Battery").unwrap(),
                        bases: vec![str::parse("urn:pypi:spiri-core:2.0:spiricore.Thing").unwrap()],
                    },
                },
                json!({
                    "kind": "discovered", "request": 1, "topic": "robot/battery", "owner": "deadbeef",
                    "type": "urn:pypi:spiri-robot:1.0:spirirobot.Battery",
                    "bases": ["urn:pypi:spiri-core:2.0:spiricore.Thing"],
                }),
            ),
            (
                Notice::Schema {
                    request,
                    result: Ok(yaml("{type: object}")),
                },
                json!({"kind": "schema", "request": 1, "schema": {"type": "object"}}),
            ),
            (
                Notice::Schema {
                    request,
                    result: Err(ReplyError::Remote {
                        kind: "KeyError".into(),
                        message: "no schema".into(),
                    }),
                },
                json!({"kind": "schema", "request": 1, "error": {"kind": "KeyError", "message": "no schema"}}),
            ),
            (
                Notice::Schema {
                    request,
                    result: Ok(unencodable()),
                },
                json!({"kind": "schema", "request": 1, "error": {"kind": "Undecodable", "message": "NaN has no JSON form"}}),
            ),
            (
                Notice::RequestEnded {
                    request,
                    end: RequestEnd::Done,
                },
                json!({"kind": "ended", "request": 1, "end": "done"}),
            ),
            (
                Notice::RequestEnded {
                    request,
                    end: RequestEnd::Failed,
                },
                json!({"kind": "ended", "request": 2, "end": "failed"}),
            ),
            (
                Notice::RequestEnded {
                    request,
                    end: RequestEnd::CutShort,
                },
                json!({"kind": "ended", "request": 3, "end": "cutShort"}),
            ),
        ];
        for (notice, expected) in cases {
            let got = bridge.notice(notice.clone());
            assert_eq!(got, expected, "{notice:?}");
        }
    }

    #[test]
    fn a_call_the_bridge_cannot_read_is_answered_bad_data() {
        let (mut bridge, _, object) = bridge_with_object();
        let call = IncomingCall {
            query: QueryId(41),
            object,
            method: "set_limit".into(),
            key: "robot/battery/@set_limit".into(),
            key_args: vec![("percent".into(), "80".into())],
            parameters: "&x=1".into(),
            args: unencodable(),
            payload: Some(Sample::new(vec![1u8], "application/json")),
        };
        // The page hears it as bad data on the call's key, not as a call it can't answer.
        let why = bridge.notice(Notice::Call(call.clone()));
        assert_eq!(why["kind"], "badData");
        assert_eq!(why["path"], "robot/battery/@set_limit");
        assert!(!why["reason"].as_str().unwrap().is_empty(), "{why}");
        // A call it can read carries its arguments, its key's placeholders and its payload.
        let readable = IncomingCall {
            args: yaml("{percent: 80}"),
            ..call
        };
        let got = bridge.notice(Notice::Call(readable));
        assert_eq!(got["kind"], "call");
        assert_eq!(got["query"], 41);
        assert_eq!(got["keyArgs"], json!({"percent": "80"}));
        assert_eq!(got["parameters"], "&x=1");
        assert_eq!(got["args"]["value"], json!({"percent": 80}));
        assert_eq!(got["payload"]["encoding"], "application/json");
        // The core refuses a query it never got, and the bridge forgets its own record of it:
        // the next answer is refused before the core is asked.
        let why = bridge.reply(41.0, r#"{"value": 3}"#, 0.0).unwrap_err();
        assert!(why.contains("incoming call"), "{why}");
        // `finish` forgets the query on the bridge even when the core refuses it, so the next
        // answer is stopped by the bridge itself.
        assert!(bridge.finish(41.0, 0.0).is_err());
        assert_eq!(bridge.reply(41.0, "{}", 0.0).unwrap_err(), "no such call");
    }

    #[test]
    fn a_closed_link_says_why() {
        let mut bridge = bridge();
        assert!(!bridge.connected());
        assert!(bridge.closed().is_none());
        bridge.close(0.0);
        bridge.tick(-1.0);
        assert!(bridge.next_deadline() > 0.0);
        while bridge.poll_output().is_some() {}
        let why = bridge.closed();
        assert!(why.is_some(), "the link says why it stopped: {why:?}");
        assert!(!bridge.connected());
        assert_eq!(
            bridge.zid(),
            bridge.runtime.core().zid().0,
            "the session id passes through"
        );
        assert!(bridge.poll_notice().is_none());
    }
}
