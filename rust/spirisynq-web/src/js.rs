//! The browser's entry point: [`Bridge`] for JavaScript, through wasm-bindgen. Every method
//! passes straight through; errors become JavaScript `Error`s.

use wasm_bindgen::prelude::*;

use crate::bridge::Bridge;

fn js(e: String) -> JsError {
    JsError::new(&e)
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console)]
    fn error(message: &str);
}

/// Report a panic on the console before the core stops: a panic is a bug, and the core can't
/// be used after one.
fn report_panics() {
    std::panic::set_hook(Box::new(|info| {
        error(&format!("SpiriSynq core panicked: {info}"))
    }));
}

/// The SpiriSynq core over a zenoh client session, for the TypeScript package to drive.
#[wasm_bindgen]
pub struct Core(Bridge);

#[wasm_bindgen]
impl Core {
    #[wasm_bindgen(constructor)]
    pub fn new(zid: &[u8], sn: u32, now: f64) -> Result<Core, JsError> {
        report_panics();
        Bridge::new(zid, sn, now).map(Core).map_err(js)
    }

    pub fn zid(&self) -> String {
        self.0.zid()
    }

    pub fn connected(&self) -> bool {
        self.0.connected()
    }

    pub fn closed(&self) -> Option<String> {
        self.0.closed()
    }

    pub fn receive(&mut self, batch: &[u8], now: f64) {
        self.0.receive(batch, now);
    }

    pub fn tick(&mut self, now: f64) {
        self.0.tick(now);
    }

    #[wasm_bindgen(js_name = nextDeadline)]
    pub fn next_deadline(&self) -> f64 {
        self.0.next_deadline()
    }

    pub fn close(&mut self, now: f64) {
        self.0.close(now);
    }

    #[wasm_bindgen(js_name = pollOutput)]
    pub fn poll_output(&mut self) -> Option<Vec<u8>> {
        self.0.poll_output()
    }

    #[wasm_bindgen(js_name = pollNotice)]
    pub fn poll_notice(&mut self) -> Option<String> {
        self.0.poll_notice()
    }

    #[wasm_bindgen(js_name = addType)]
    pub fn add_type(&mut self, schema: &str) -> Result<u32, JsError> {
        self.0.add_type(schema).map_err(js)
    }

    #[wasm_bindgen(js_name = createOwner)]
    pub fn create_owner(
        &mut self,
        topic: &str,
        type_: u32,
        options: &str,
        now: f64,
    ) -> Result<u32, JsError> {
        self.0.create_owner(topic, type_, options, now).map_err(js)
    }

    #[wasm_bindgen(js_name = createMirror)]
    pub fn create_mirror(
        &mut self,
        topic: &str,
        type_: u32,
        options: &str,
        now: f64,
    ) -> Result<u32, JsError> {
        self.0.create_mirror(topic, type_, options, now).map_err(js)
    }

    #[wasm_bindgen(js_name = closeObject)]
    pub fn close_object(&mut self, object: u32, now: f64) -> Result<(), JsError> {
        self.0.close_object(object, now).map_err(js)
    }

    #[wasm_bindgen(js_name = setField)]
    pub fn set_field(
        &mut self,
        object: u32,
        path: &str,
        value: &str,
        now: f64,
    ) -> Result<bool, JsError> {
        self.0.set_field(object, path, value, now).map_err(js)
    }

    #[wasm_bindgen(js_name = setFieldLocal)]
    pub fn set_field_local(
        &mut self,
        object: u32,
        path: &str,
        value: &str,
        now: f64,
    ) -> Result<bool, JsError> {
        self.0.set_field_local(object, path, value, now).map_err(js)
    }

    #[wasm_bindgen(js_name = sendRaw)]
    pub fn send_raw(
        &mut self,
        object: u32,
        path: &str,
        payload: &[u8],
        encoding: &str,
        attachment: Option<Vec<u8>>,
        priority: Option<String>,
        reliable: Option<bool>,
        now: f64,
    ) -> Result<(), JsError> {
        self.0
            .send_raw(
                object,
                path,
                payload,
                encoding,
                attachment,
                priority.as_deref(),
                reliable,
                now,
            )
            .map_err(js)
    }

    #[wasm_bindgen(js_name = sendValue)]
    pub fn send_value(
        &mut self,
        object: u32,
        path: &str,
        value: &str,
        attachment: Option<Vec<u8>>,
        priority: Option<String>,
        reliable: Option<bool>,
        now: f64,
    ) -> Result<(), JsError> {
        self.0
            .send_value(
                object,
                path,
                value,
                attachment,
                priority.as_deref(),
                reliable,
                now,
            )
            .map_err(js)
    }

    #[wasm_bindgen(js_name = yamlDecode)]
    pub fn yaml_decode(&self, payload: &[u8]) -> Result<String, JsError> {
        self.0.yaml_decode(payload).map_err(js)
    }

    #[wasm_bindgen(js_name = yamlEncode)]
    pub fn yaml_encode(&self, value: &str) -> Result<Vec<u8>, JsError> {
        self.0.yaml_encode(value).map_err(js)
    }

    /// Call a method with a sample of the page's own: its `beforeCall`. The arguments are flat
    /// because wasm-bindgen passes each one across on its own.
    #[allow(clippy::too_many_arguments)]
    #[wasm_bindgen(js_name = callRaw)]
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
    ) -> Result<u32, JsError> {
        self.0
            .call_raw(
                object, method, key_args, payload, encoding, attachment, options, now,
            )
            .map_err(js)
    }

    #[wasm_bindgen(js_name = replyRaw)]
    pub fn reply_raw(
        &mut self,
        query: f64,
        payload: &[u8],
        encoding: &str,
        attachment: Option<Vec<u8>>,
        now: f64,
    ) -> Result<(), JsError> {
        self.0
            .reply_raw(query, payload, encoding, attachment, now)
            .map_err(js)
    }

    pub fn field(&self, object: u32, path: &str) -> Result<String, JsError> {
        self.0.field(object, path).map_err(js)
    }

    pub fn alive(&self, object: u32) -> Result<bool, JsError> {
        self.0.alive(object).map_err(js)
    }

    #[wasm_bindgen(js_name = hasListeners)]
    pub fn has_listeners(&self, object: u32, path: Option<String>) -> Result<bool, JsError> {
        self.0.has_listeners(object, path.as_deref()).map_err(js)
    }

    pub fn subscribe(&mut self, object: u32, path: &str, now: f64) -> Result<bool, JsError> {
        self.0.subscribe(object, path, now).map_err(js)
    }

    pub fn unsubscribe(&mut self, object: u32, path: &str, now: f64) -> Result<bool, JsError> {
        self.0.unsubscribe(object, path, now).map_err(js)
    }

    pub fn rehydrate(&mut self, object: u32, now: f64) -> Result<(), JsError> {
        self.0.rehydrate(object, now).map_err(js)
    }

    pub fn call(
        &mut self,
        object: u32,
        method: &str,
        args: &str,
        options: &str,
        now: f64,
    ) -> Result<u32, JsError> {
        self.0.call(object, method, args, options, now).map_err(js)
    }

    pub fn reply(&mut self, query: f64, value: &str, now: f64) -> Result<(), JsError> {
        self.0.reply(query, value, now).map_err(js)
    }

    pub fn finish(&mut self, query: f64, now: f64) -> Result<(), JsError> {
        self.0.finish(query, now).map_err(js)
    }

    #[wasm_bindgen(js_name = replyError)]
    pub fn reply_error(
        &mut self,
        query: f64,
        kind: &str,
        message: &str,
        now: f64,
    ) -> Result<(), JsError> {
        self.0.reply_error(query, kind, message, now).map_err(js)
    }

    pub fn discover(
        &mut self,
        prefix: Option<String>,
        type_id: Option<String>,
        now: f64,
    ) -> Result<u32, JsError> {
        self.0
            .discover(prefix.as_deref(), type_id.as_deref(), now)
            .map_err(js)
    }

    #[wasm_bindgen(js_name = fetchSchema)]
    pub fn fetch_schema(&mut self, topic: &str, now: f64) -> Result<u32, JsError> {
        self.0.fetch_schema(topic, now).map_err(js)
    }
}

/// Generate modules from schema files: what `npx spirisynq schema generate` calls. The generator
/// is the core's own, so the npm command line and `synq schema generate` write the same modules.
#[cfg(feature = "gen")]
#[wasm_bindgen(js_name = generate)]
pub fn generate_schemas(lang: &str, inputs: &str) -> Result<String, JsError> {
    report_panics();
    crate::codegen::generate(lang, inputs).map_err(js)
}
