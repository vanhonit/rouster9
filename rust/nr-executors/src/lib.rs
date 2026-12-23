//! Unit F2: the standard upstream executor of 9router (`open-sse/executors/base.js`,
//! `default.js`, `index.js`), ported as a plain crate over injected hooks and transport (ADR-042).
//! The proof is `rust/testkit/f2-exec-diff.mjs`, not a bridged value recorder: it compares the
//! live original's calls and timer/log trace with `examples/f2_exec_probe.rs` byte for byte.
#![forbid(unsafe_code)]

pub mod abort;
pub mod error;
pub mod headers;
pub mod hooks;
pub mod registry;
pub mod token_refresh;
pub mod transport;

pub mod base;
pub mod claude;
pub mod codex;
pub mod default;

pub use abort::{AbortController, AbortSignal};
pub use base::{BaseExecutor, ExecuteArgs, ExecuteOutput, Executor};
pub use claude::ClaudeExecutor;
pub use codex::CodexExecutor;
pub use default::DefaultExecutor;
pub use error::{ExecError, ExecFailure};
pub use transport::{Transport, UpstreamRequest, UpstreamResponse};
