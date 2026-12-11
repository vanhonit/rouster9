//! Unit A2 of the 9router port (ADR-024): where the app keeps its data, and the machine id.
//!
//! Ported statement by statement from v0.5.131:
//! - `src/lib/dataDir.js` → [`data_dir`]
//! - `src/lib/db/paths.js` → [`db_paths`]
//! - `src/shared/utils/machineId.js` + `src/shared/utils/machine.js` → [`machine_id`]
//! - `open-sse/shared/machineId.js` → [`osse_machine_id`] (a separate variant on purpose)
//! - `node-machine-id` 1.1.12 `machineIdSync` → [`node_machine_id`]
//!
//! Node built-ins the originals lean on are ported too, so strings come out byte-equal:
//! `path.posix.join` ([`node_path_posix`]), `path.win32.join` ([`node_path_win32`]),
//! `String.prototype.trim` and the regex `\s` class ([`js`]), `os.homedir()` ([`host`]).
#![forbid(unsafe_code)]

pub mod data_dir;
pub mod db_paths;
pub mod host;
pub mod js;
pub mod machine_id;
pub mod node_machine_id;
pub mod node_path_posix;
pub mod node_path_win32;
pub mod osse_machine_id;

pub use data_dir::{APP_NAME, get_data_dir};
pub use db_paths::{DbPaths, LegacyFiles};
pub use host::Host;
pub use machine_id::MachineIdentity;
pub use osse_machine_id::OsseMachineId;
