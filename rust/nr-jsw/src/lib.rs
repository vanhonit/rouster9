//! JS semantics over serde_json Value, extracted from the js.rs of nr-db and the jsv.rs of
//! nr-config, shared by the per-file crates of ADR-031 in rust/DECISIONS.md.
#![forbid(unsafe_code)]

mod error;
mod js;

pub use error::*;
pub use js::*;

/// Strict-mode property access on a `Value` (get, set, del, at, opt, spread, json_clone).
pub mod props;

/// The process environment as the original reads it: `process.cwd()`, `os.tmpdir()`,
/// `process.platform`, with the recorder's environment pin (ADR-034).
pub mod env;

pub mod console;
