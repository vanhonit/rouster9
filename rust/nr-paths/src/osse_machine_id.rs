//! `open-sse/shared/machineId.js`: the machine id the grok-cli executor sends upstream.
//!
//! A separate variant on purpose: unlike [`crate::machine_id`], it never reads or writes
//! `DATA_DIR/machine-id`, ignores `MACHINE_ID_SALT`, and keeps its own process-lifetime cache.

use std::sync::OnceLock;

use crate::host::Host;
use crate::machine_id::{DEFAULT_SALT, hash16, random_uuid};
use crate::node_machine_id::machine_id_sync;

pub struct OsseMachineId {
    host: Host,
    /// machineId.js:4 `cachedRawId`
    cached_raw_id: OnceLock<String>,
}

impl OsseMachineId {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            cached_raw_id: OnceLock::new(),
        }
    }

    /// machineId.js:6-14 `loadRawMachineId()`.
    fn load_raw_machine_id(&self) -> String {
        self.cached_raw_id
            .get_or_init(|| machine_id_sync(&self.host, false).unwrap_or_else(|_| random_uuid()))
            .clone()
    }

    /// machineId.js:16-19 `getConsistentMachineId(salt = "endpoint-proxy-salt")`.
    /// A JS default parameter applies only to `undefined` (`None`); an explicit "" is used.
    pub fn get_consistent_machine_id(&self, salt: Option<&str>) -> String {
        let salt = salt.unwrap_or(DEFAULT_SALT);
        hash16(&format!("{}{salt}", self.load_raw_machine_id()))
    }
}
