#![forbid(unsafe_code)]
//! Unit F3: the chat core of 9router (`open-sse/handlers/chatCore.js` and its three response
//! handlers), ported as a plain crate over injected seams (ADR-044, the ADR-042 pattern):
//! `UsageStore` for `@/lib/usageDb.js`, `RequestTrace` for the request logger, `StreamSink` for
//! the client's bytes, `CredentialRefresher` for the token refresh, `SaverClients` for the
//! network savers (fail-open), `BypassPolicy`, `Hooks` for clock/random/uuid/timers, and executor
//! dispatch through `nr-executors`. The proof is `rust/testkit/f3-exec-diff.mjs`: the original
//! `handleChatCore` runs offline under `f3-loader.mjs` and the two sides emit the same rows.
//!
//! Until the port lands, the probe answers the explicit `NOT_PORTED` row: the harness's RED
//! baseline is the honest state, never a shape-matching imitation of the Node rows.
/// Printed lines are kept for the dashboard's console page as well (`nr_jsw::console`).
macro_rules! println {
    ($($text:tt)*) => { nr_jsw::console::out(&format!($($text)*)) };
}
macro_rules! eprintln {
    ($($text:tt)*) => { nr_jsw::console::err(&format!($($text)*)) };
}

pub mod core;
pub mod error_result;
pub mod forced_sse;
mod linked_images;
pub mod live_stream;
pub mod non_streaming;
pub mod recorders;
pub mod request_detail;
mod savers;
pub mod seams;
pub mod session_store;
pub mod sse_stream;
pub mod stream_controller;
pub mod stream_to_json;
pub mod streaming;
pub mod token_refresh;
pub mod usage_tracking;

pub use core::{handle_chat_core, handle_chat_core_logged};
pub use seams::ChatExecutor;

// `open-sse/handlers/chatCore.js:66-535` returns a structured result rather than throwing for upstream HTTP errors.
#[derive(Debug)]
pub struct ChatCoreError(pub String);
impl std::fmt::Display for ChatCoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ChatCoreError {}
impl From<String> for ChatCoreError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// The row the Rust probe emits while `handle_chat_core` is not ported (the RED baseline of
/// `rust/testkit/f3-exec-diff.mjs`); the probe exits with `STUB_EXIT` so no runner mistakes it
/// for an answer.
pub const NOT_PORTED_ROW: &str = "{\"ev\":\"result\",\"ok\":false,\"error\":{\"name\":\"Error\",\"message\":\"NOT_PORTED handleChatCore\"}}";

/// The probe's exit code while it is a stub.
pub const STUB_EXIT: i32 = 3;
