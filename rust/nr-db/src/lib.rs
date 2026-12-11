//! Unit A3 of the 9router port: the SQLite layer (ADR-013, ADR-025).
//!
//! Ported statement by statement from v0.5.131:
//! - `src/lib/db/schema.js` → [`schema`]
//! - `src/lib/db/migrate.js` + `migrations/` → [`migrate`]
//! - `src/lib/db/backup.js` → [`backup`]
//! - `src/lib/db/driver.js` + `adapters/nodeSqliteAdapter.js` → [`adapter`]
//! - `src/lib/db/helpers/*` → [`helpers`]
//! - `src/lib/db/repos/*` → [`repos`]
//!
//! Rows and JSON columns are `serde_json::Value` with `preserve_order`, so object key order is
//! the original's. A JS `undefined` is the marker value `{"$undefined": true}` ([`js`]).
#![forbid(unsafe_code)]
// The port of settingsRepo.js holds the settings defaults as one `json!` literal, like the
// original's object literal. serde_json's `json!` recurses once per nested key and array
// element, which exceeds rustc's default limit of 128 for that literal.
#![recursion_limit = "512"]

pub mod adapter;
pub mod backup;
pub mod clock;
pub mod driver;
pub mod error;
pub mod errors;
pub mod helpers;
pub mod js;
pub mod migrate;
pub mod repos;
pub mod runtime;
pub mod schema;
pub mod services;

pub use adapter::{Adapter, OsRandom, RandomSource, Recorder, RunResult, open, open_readonly};
pub use clock::{Clock, SystemClock};
pub use driver::{Driver, InitOptions, init};
pub use error::{Error, Result};
pub use services::{Deps, EnvSource, ProcessEnv};
