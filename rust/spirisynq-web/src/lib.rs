//! SpiriSynq in the browser: the core over a zenoh client session, on a WebSocket the page
//! carries. See `rust/ARCHITECTURE.md`.

pub mod bridge;
pub mod client;
#[cfg(feature = "gen")]
pub mod codegen;
pub mod encoding;
#[cfg(target_arch = "wasm32")]
mod js;
pub mod link;
pub mod runtime;
