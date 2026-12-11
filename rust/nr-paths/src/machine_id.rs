//! `src/shared/utils/machineId.js` and `src/shared/utils/machine.js`: the app's machine id.
//!
//! The raw id is persisted in `DATA_DIR/machine-id`, so the CLI, the server and the middleware
//! see the same value; a random secret in `DATA_DIR/auth/cli-secret` is mixed in for the CLI
//! auth salt only. Both are read once per process (the JS module-level caches).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use crate::host::Host;
use crate::js;
use crate::node_machine_id::machine_id_sync;

/// machineId.js:10
pub const CLI_AUTH_SALT: &str = "9r-cli-auth";
/// machineId.js:50, the last fallback of `saltValue`.
pub const DEFAULT_SALT: &str = "endpoint-proxy-salt";

pub struct MachineIdentity {
    host: Host,
    data_dir: String,
    /// machineId.js:7
    machine_id_file: String,
    /// machineId.js:8
    auth_dir: String,
    /// machineId.js:9
    cli_secret_file: String,
    cached_raw_id: OnceLock<String>,
    cached_cli_secret: OnceLock<String>,
}

/// `fs.writeFileSync(file, data, { mode: 0o600 })`: open for writing, create with mode 0600
/// (umask applies; an existing file keeps its mode), truncate.
fn write_file_sync(path: &str, data: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(data.as_bytes())
}

/// `fs.readFileSync(file, 'utf8').trim()`; `None` where the original's `catch {}` swallows.
fn read_trimmed(path: &str) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(js::trim(&String::from_utf8_lossy(&bytes)).to_owned())
}

/// `crypto.createHash('sha256').update(s).digest('hex').substring(0, 16)`
pub(crate) fn hash16(s: &str) -> String {
    let mut hex = hex::encode(Sha256::digest(s.as_bytes()));
    hex.truncate(16);
    hex
}

/// `crypto.randomUUID()`
pub(crate) fn random_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl MachineIdentity {
    pub fn new(host: Host, data_dir: &str) -> Self {
        let auth_dir = host.join(&[data_dir, "auth"]);
        Self {
            machine_id_file: host.join(&[data_dir, "machine-id"]),
            cli_secret_file: host.join(&[&auth_dir, "cli-secret"]),
            auth_dir,
            data_dir: data_dir.into(),
            host,
            cached_raw_id: OnceLock::new(),
            cached_cli_secret: OnceLock::new(),
        }
    }

    /// machineId.js:16-32 `loadRawMachineId()`.
    fn load_raw_machine_id(&self) -> String {
        self.cached_raw_id
            .get_or_init(|| {
                if let Some(id) = read_trimmed(&self.machine_id_file).filter(|s| !s.is_empty()) {
                    return id;
                }
                let id = machine_id_sync(&self.host, false).unwrap_or_else(|_| random_uuid());
                // Both writes are best effort: `catch {}` in the original.
                let _ = fs::create_dir_all(&self.data_dir);
                let _ = write_file_sync(&self.machine_id_file, &id);
                id
            })
            .clone()
    }

    /// machineId.js:35-47 `loadCliSecret()`. `crypto.randomBytes` throws only when the OS
    /// random source fails; that error reaches the caller, as in the original.
    fn load_cli_secret(&self) -> io::Result<String> {
        if let Some(secret) = self.cached_cli_secret.get() {
            return Ok(secret.clone());
        }
        if let Some(secret) = read_trimmed(&self.cli_secret_file).filter(|s| !s.is_empty()) {
            return Ok(self.cached_cli_secret.get_or_init(|| secret).clone());
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        let secret = self
            .cached_cli_secret
            .get_or_init(|| hex::encode(bytes))
            .clone();
        let _ = fs::create_dir_all(&self.auth_dir);
        let _ = write_file_sync(&self.cli_secret_file, &secret);
        Ok(secret)
    }

    /// machineId.js:49-54 `getConsistentMachineId(salt = null)`.
    /// `salt || process.env.MACHINE_ID_SALT || 'endpoint-proxy-salt'`: "" falls through.
    pub fn get_consistent_machine_id(&self, salt: Option<&str>) -> io::Result<String> {
        let salt_value = salt
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| self.host.var("MACHINE_ID_SALT").filter(|s| !s.is_empty()))
            .unwrap_or_else(|| DEFAULT_SALT.to_owned());
        let raw = self.load_raw_machine_id();
        let extra = if salt_value == CLI_AUTH_SALT {
            self.load_cli_secret()?
        } else {
            String::new()
        };
        Ok(hash16(&format!("{raw}{salt_value}{extra}")))
    }

    /// machineId.js:56-58 `getRawMachineId()`.
    pub fn get_raw_machine_id(&self) -> String {
        self.load_raw_machine_id()
    }

    /// machine.js:4-6 `getMachineId()`.
    pub fn get_machine_id(&self) -> io::Result<String> {
        self.get_consistent_machine_id(None)
    }
}

/// machineId.js:64-66 `isBrowser()`: `typeof window !== 'undefined'`, always false on the
/// server, which is the only place the Rust app runs.
pub const fn is_browser() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("nr-paths-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        dir.to_string_lossy().into_owned()
    }

    // node -e 'const c=require("crypto"),h=s=>c.createHash("sha256").update(s).digest("hex").substring(0,16);
    //   console.log(h("fake-raw-id-0001x"), h("fake-raw-id-0001endpoint-proxy-salt"))'
    //   => eded06834920a54f 949d3463dc37f3ed
    #[test]
    fn seeded_id_is_trimmed_and_hashed() {
        let root = temp_root("seeded");
        let _ = fs::write(format!("{root}/machine-id"), "  fake-raw-id-0001\n");
        let host = Host::fixed("darwin", "arm64", &[], None);
        let ids = MachineIdentity::new(host, &root);
        assert_eq!(ids.get_raw_machine_id(), "fake-raw-id-0001");
        assert_eq!(
            ids.get_consistent_machine_id(Some("x")).ok().as_deref(),
            Some("eded06834920a54f")
        );
        assert_eq!(
            ids.get_consistent_machine_id(Some("")).ok().as_deref(),
            Some("949d3463dc37f3ed")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn env_salt_applies_only_when_salt_is_falsy() {
        let root = temp_root("envsalt");
        let _ = fs::write(format!("{root}/machine-id"), "fake-raw-id-0001");
        let host = Host::fixed("darwin", "arm64", &[("MACHINE_ID_SALT", "x")], None);
        let ids = MachineIdentity::new(host, &root);
        assert_eq!(
            ids.get_machine_id().ok().as_deref(),
            Some("eded06834920a54f")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn is_browser_is_false() {
        assert!(!is_browser());
    }
}
