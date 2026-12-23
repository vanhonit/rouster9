//! P1 explicit production startup (`rust/PRODUCTION.md`, ADR-054).
//!
//! The binary starts in exactly one of three explicit modes; without one it refuses to start:
//!
//! - `NROUTER_RUN_MODE=standalone` (ADR-055) — Rust alone: the production validation without
//!   `NROUTER_STANDALONE_DIR`, no Node child, and 501 for whatever is not ported.
//! - `FRONT_DOOR_SHARED_SANDBOX=1` — the test launcher behind the replay harness. The
//!   behaviour is the generated front door's, unchanged: the recording launcher starts the
//!   original on sandbox data (ADR-014).
//! - `NROUTER_RUN_MODE=production` — the production startup: a fully validated configuration,
//!   the real Next standalone server as the child on loopback, shared non-test secrets, and
//!   fail-closed startup (every configuration error refuses the start before the database
//!   opens).
//!
//! The parser is pure: it reads through an injected `lookup`, so the tests inject values
//! instead of mutating the process environment, and every error names the configuration
//! field, never a value (a refusal must not echo a secret).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

/// `NROUTER_RUN_MODE=production`: the only way a production start is requested.
pub const RUN_MODE: &str = "NROUTER_RUN_MODE";
/// The hybrid production value of `NROUTER_RUN_MODE`.
pub const PRODUCTION: &str = "production";
/// `NROUTER_RUN_MODE=standalone` (ADR-055): this process is the only one; no Node.
pub const STANDALONE: &str = "standalone";

/// The repository `package.json`, embedded at build time so that the standalone binary never
/// reads the build machine's path.
const BUILD_PACKAGE: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../package.json"));

/// The `version` of the `package.json` this binary was built from.
pub fn build_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        serde_json::from_str::<serde_json::Value>(BUILD_PACKAGE)
            .ok()
            .and_then(|package| package["version"].as_str().map(str::to_owned))
            // INFALLIBLE in a tested build: `the_build_version_is_embedded` pins it.
            .unwrap_or_else(|| "0.0.0".to_owned())
    })
}
/// The test launcher marker: `FRONT_DOOR_SHARED_SANDBOX=1` is the only recognized sandbox
/// value (`rust/testkit/front-door-launcher.mjs`).
pub const SANDBOX: &str = "FRONT_DOOR_SHARED_SANDBOX";
pub const SANDBOX_ON: &str = "1";
/// The caller sets `NODE_ENV` for this process and for the child; production requires
/// `production` and never sets it itself.
pub const NODE_ENV: &str = "NODE_ENV";
/// The persistent data directory: required, absolute, nonempty.
pub const DATA_DIR: &str = "DATA_DIR";
/// The Next standalone distribution: required, absolute, holding the entry and its `server.js`.
pub const STANDALONE_DIR: &str = "NROUTER_STANDALONE_DIR";
/// The standalone entry the child runs directly (`node custom-server.js`).
pub const STANDALONE_ENTRY: &str = "custom-server.js";
/// The standalone server beside the entry, which `custom-server.js` requires.
pub const STANDALONE_SERVER: &str = "server.js";
/// The child binds the loopback address only (ADR-051's restriction stands).
pub const CHILD_HOSTNAME: &str = "127.0.0.1";
/// Required length of the shared auth secrets (`JWT_SECRET`, `API_KEY_SECRET`,
/// `MACHINE_ID_SALT`).
pub const SECRET_LEN: usize = 32;
/// Required length of the initial dashboard password.
pub const PASSWORD_LEN: usize = 12;
/// The production public port, when `PORT` does not say otherwise.
pub const DEFAULT_PORT: u16 = 20128;
pub const JWT_SECRET: &str = "JWT_SECRET";
pub const API_KEY_SECRET: &str = "API_KEY_SECRET";
pub const MACHINE_ID_SALT: &str = "MACHINE_ID_SALT";
pub const INITIAL_PASSWORD: &str = "INITIAL_PASSWORD";
pub const HOST: &str = "HOST";
pub const PORT: &str = "PORT";
/// The home directory. In the test launcher mode it must be the launcher's sandbox home,
/// never the operator's real one (the 2026-12-12 incident: a bare front door opened the real
/// database under the real `HOME`).
pub const HOME: &str = "HOME";
/// Where the test launcher creates its sandbox home and data directories, relative to the
/// repository root (`rust/testkit/front-door-launcher.mjs`: `${scratch}/home-${pid}` and
/// `${scratch}/data-${pid}` under exactly this directory).
pub const SANDBOX_SCRATCH: &str = "rust/testkit/.scratch/front-door";
/// The fallback log of the generated front door (`rust/app/src/original.rs`): every fallback
/// appends the method and path of the request to this file. Production refuses to start with
/// it set — it would silently record production traffic.
pub const FALLBACK_LOG: &str = "RUST_ANYTHING_FALLBACK_LOG";
/// The replay journal of the generated front door (`rust/app/src/original.rs`, `journal`):
/// every fallback appends a line (method, path, body length and digest). Production refuses to
/// start with it set — it would silently record production traffic.
pub const FALLBACK_JOURNAL: &str = "RUST_ANYTHING_FALLBACK_JOURNAL";

/// How the binary starts. There is no implicit default: with neither marker the start is
/// refused.
#[derive(Debug)]
pub enum Mode {
    /// `FRONT_DOOR_SHARED_SANDBOX=1`: the replay/record harness, behaviour unchanged.
    Test,
    /// `NROUTER_RUN_MODE=production` with a fully validated configuration.
    Production(ProductionConfig),
    /// `NROUTER_RUN_MODE=standalone` with a fully validated configuration.
    Standalone(StandaloneConfig),
    /// Refused before anything starts; [`StartupRefusal::messages`] name the fields, never
    /// the values.
    Refused(StartupRefusal),
}

/// Everything production needs, validated. Deliberately no secret values: the child inherits
/// the process environment, which this process never mutates.
#[derive(Debug)]
pub struct ProductionConfig {
    pub data_dir: PathBuf,
    pub standalone_dir: PathBuf,
    /// Loopback only during P1.
    pub host: IpAddr,
    pub port: u16,
}

/// Everything standalone needs, validated: production without the Node distribution.
#[derive(Debug)]
pub struct StandaloneConfig {
    pub data_dir: PathBuf,
    /// Loopback only (ADR-051).
    pub host: IpAddr,
    pub port: u16,
}

/// The reasons a start was refused. Every message names its configuration field and never a
/// value.
#[derive(Debug)]
pub struct StartupRefusal(Vec<ConfigError>);

impl StartupRefusal {
    pub fn messages(&self) -> Vec<String> {
        self.0.iter().map(|error| error.to_string()).collect()
    }
}

/// One configuration error: the field it names and why, never the value that failed.
#[derive(Debug)]
pub struct ConfigError {
    field: &'static str,
    reason: String,
}

impl ConfigError {
    fn new(field: &'static str, reason: impl Into<String>) -> Self {
        Self {
            field,
            reason: reason.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

/// Detects the start mode. `lookup` reads one variable of an environment: the process
/// environment in `main`, an injected table in tests.
pub fn detect(lookup: impl Fn(&str) -> Option<String>) -> Mode {
    let sandbox = lookup(SANDBOX).is_some_and(|value| value == SANDBOX_ON);
    match lookup(RUN_MODE)
        .filter(|value| !value.is_empty())
        .as_deref()
    {
        Some(PRODUCTION) if sandbox => refused(vec![ConfigError::new(
            SANDBOX,
            "must not be `1` while NROUTER_RUN_MODE=production: the test launcher and production are mutually exclusive",
        )]),
        Some(PRODUCTION) => production_config(&lookup),
        Some(STANDALONE) if sandbox => refused(vec![ConfigError::new(
            SANDBOX,
            "must not be `1` while NROUTER_RUN_MODE=standalone: the test launcher and standalone are mutually exclusive",
        )]),
        Some(STANDALONE) => standalone_config(&lookup),
        Some(_) => refused(vec![ConfigError::new(
            RUN_MODE,
            "only the values `production` and `standalone` are accepted (the test launcher starts with FRONT_DOOR_SHARED_SANDBOX=1)",
        )]),
        None if sandbox => Mode::Test,
        None => refused(vec![ConfigError::new(
            RUN_MODE,
            "startup needs an explicit mode: NROUTER_RUN_MODE=production or standalone, or FRONT_DOOR_SHARED_SANDBOX=1 for the test launcher",
        )]),
    }
}

/// Validates the whole production configuration. Every check runs, so one refusal names every
/// field at fault; the standalone distribution's files are checked here too, before anything
/// opens.
fn production_config(lookup: &impl Fn(&str) -> Option<String>) -> Mode {
    let mut errors = Vec::new();
    let (data_dir, host, port) = common_config(lookup, &mut errors);
    if let Err(error) = required_secret(lookup, INITIAL_PASSWORD, PASSWORD_LEN) {
        errors.push(error);
    }
    let standalone_dir = match required_absolute(lookup, STANDALONE_DIR) {
        Ok(path) => Some(path),
        Err(error) => {
            errors.push(error);
            None
        }
    };
    if let Some(dir) = standalone_dir.as_ref() {
        for missing in [STANDALONE_ENTRY, STANDALONE_SERVER]
            .into_iter()
            .filter(|name| !dir.join(name).is_file())
        {
            errors.push(ConfigError::new(
                STANDALONE_DIR,
                format!("must contain {missing}"),
            ));
        }
    }

    match (data_dir, standalone_dir, host, port) {
        (Some(data_dir), Some(standalone_dir), Some(host), Some(port)) if errors.is_empty() => {
            Mode::Production(ProductionConfig {
                data_dir,
                standalone_dir,
                host,
                port,
            })
        }
        _ => refused(errors),
    }
}

/// The standalone configuration: the checks production shares with it. `INITIAL_PASSWORD` may be
/// left out: then the original's default opens the dashboard, from this machine only, until the user
/// sets a password (`nr_auth::routes::login`). Naming the default here stays refused, because that
/// would switch the check for remote callers off.
fn standalone_config(lookup: &impl Fn(&str) -> Option<String>) -> Mode {
    let mut errors = Vec::new();
    if lookup(INITIAL_PASSWORD).is_some_and(|value| !value.is_empty())
        && let Err(error) = required_secret(lookup, INITIAL_PASSWORD, PASSWORD_LEN)
    {
        errors.push(error);
    }
    match common_config(lookup, &mut errors) {
        (Some(data_dir), Some(host), Some(port)) if errors.is_empty() => {
            Mode::Standalone(StandaloneConfig {
                data_dir,
                host,
                port,
            })
        }
        _ => refused(errors),
    }
}

/// The checks of both serving modes: `NODE_ENV`, `DATA_DIR`, the shared secrets, the refused replay
/// logs, the loopback `HOST` and the `PORT`.
fn common_config(
    lookup: &impl Fn(&str) -> Option<String>,
    errors: &mut Vec<ConfigError>,
) -> (Option<PathBuf>, Option<IpAddr>, Option<u16>) {
    match lookup(NODE_ENV)
        .filter(|value| !value.is_empty())
        .as_deref()
    {
        Some(PRODUCTION) => {}
        Some(_) | None => errors.push(ConfigError::new(
            NODE_ENV,
            "must be set to `production` by the caller, for this process and for the child",
        )),
    }

    let data_dir = match required_absolute(lookup, DATA_DIR) {
        Ok(path) => Some(path),
        Err(error) => {
            errors.push(error);
            None
        }
    };

    for field in [JWT_SECRET, API_KEY_SECRET, MACHINE_ID_SALT] {
        if let Err(error) = required_secret(lookup, field, SECRET_LEN) {
            errors.push(error);
        }
    }

    // The replay journal and the fallback log would record production traffic (method, path,
    // body length and digest) behind this start's back. Their comment claims production never
    // journals, but the parent process reads both from the inherited environment — so a start
    // that finds either refuses instead of recording (ADR-054).
    for field in [FALLBACK_LOG, FALLBACK_JOURNAL] {
        if lookup(field).is_some_and(|value| !value.is_empty()) {
            errors.push(ConfigError::new(
                field,
                "must not be set for production: it would record production traffic",
            ));
        }
    }

    // Loopback only during P1 (ADR-051): a wider bind waits for its own verified unit.
    let host = match lookup(HOST).filter(|value| !value.is_empty()) {
        None => Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        Some(value) => match value.parse::<IpAddr>() {
            Ok(address) if address.is_loopback() => Some(address),
            Ok(_) => {
                errors.push(ConfigError::new(
                    HOST,
                    "must be a loopback address: wider binds wait for their own verified unit",
                ));
                None
            }
            Err(_) => {
                errors.push(ConfigError::new(HOST, "must be an IP address"));
                None
            }
        },
    };

    let port = match lookup(PORT).filter(|value| !value.is_empty()) {
        None => Some(DEFAULT_PORT),
        Some(value) => match value.parse::<u16>() {
            Ok(0) => {
                errors.push(ConfigError::new(PORT, "must be nonzero"));
                None
            }
            Ok(port) => Some(port),
            Err(_) => {
                errors.push(ConfigError::new(
                    PORT,
                    "must be a number between 1 and 65535",
                ));
                None
            }
        },
    };

    (data_dir, host, port)
}

/// A required, nonempty, absolute path.
fn required_absolute(
    lookup: &impl Fn(&str) -> Option<String>,
    field: &'static str,
) -> Result<PathBuf, ConfigError> {
    let Some(value) = lookup(field).filter(|value| !value.is_empty()) else {
        return Err(ConfigError::new(
            field,
            "is required and must be an absolute path",
        ));
    };
    let path = PathBuf::from(&value);
    if !path.is_absolute() {
        return Err(ConfigError::new(field, "must be an absolute path"));
    }
    Ok(path)
}

/// A required, nonempty secret of at least `min_len` characters that is not a known test or
/// default value.
fn required_secret(
    lookup: &impl Fn(&str) -> Option<String>,
    field: &'static str,
    min_len: usize,
) -> Result<(), ConfigError> {
    let Some(value) = lookup(field).filter(|value| !value.is_empty()) else {
        return Err(ConfigError::new(
            field,
            format!("is required and must be at least {min_len} characters"),
        ));
    };
    if value.chars().count() < min_len {
        return Err(ConfigError::new(
            field,
            format!("must be at least {min_len} characters"),
        ));
    }
    if value.trim().is_empty() {
        return Err(ConfigError::new(field, "must not be only whitespace"));
    }
    let mut characters = value.chars();
    if let Some(first) = characters.next()
        && characters.all(|character| character == first)
    {
        return Err(ConfigError::new(
            field,
            "must not be one character repeated",
        ));
    }
    if let Some(reason) = rejected_secret(&value) {
        return Err(ConfigError::new(field, reason));
    }
    Ok(())
}

/// Whether `value` is one of the values that must never serve as a production secret: the
/// original's built-in defaults (`src/lib/auth/dashboardSession.js`,
/// `src/shared/utils/apiKey.js`, `src/shared/utils/machineId.js`), the `.env.example`
/// placeholders, and the testkit launcher's test-only values
/// (`rust/testkit/front-door-launcher.mjs`). The answer names a reason, never the value.
fn rejected_secret(value: &str) -> Option<&'static str> {
    const KNOWN: &[&str] = &[
        "123456",
        "change-me",
        "change-me-to-a-long-random-secret",
        "endpoint-proxy-api-key-secret",
        "endpoint-proxy-salt",
        "TEST-JWT-ONLY-000000000000000000000000",
        "TEST-PASSWORD-ONLY",
        "TEST-API-SECRET-ONLY",
        "TEST-SALT-ONLY",
    ];
    if KNOWN.iter().any(|known| value.eq_ignore_ascii_case(known)) {
        return Some("must not be a known default or test value");
    }
    if value.to_ascii_lowercase().contains("test-") {
        return Some("must not be a test value");
    }
    None
}

/// Validates the test launcher's sandbox before anything opens a database: `HOME` and
/// `DATA_DIR` must be existing directories whose canonical paths lie strictly under the
/// canonical `scratch_root` — exactly where `front-door-launcher.mjs` creates them
/// (`${scratch}/home-${pid}`, `${scratch}/data-${pid}`). A missing directory, a file in their
/// place, a dangling symlink, or a symlink (or `..`) escaping the sandbox root is a refusal,
/// raised before `Database::start` can open anything. The messages name the variable and the
/// reason, never the path.
pub fn validate_sandbox(
    lookup: &impl Fn(&str) -> Option<std::ffi::OsString>,
    scratch_root: &std::path::Path,
) -> Result<(), StartupRefusal> {
    let canonical_root = std::fs::canonicalize(scratch_root).map_err(|_| {
        StartupRefusal(vec![ConfigError::new(
            SANDBOX,
            "the testkit sandbox root is missing: start the binary through rust/testkit/front-door-launcher.mjs, which creates it",
        )])
    })?;
    let mut errors = Vec::new();
    for field in [HOME, DATA_DIR] {
        let Some(path) = lookup(field).filter(|value| !value.is_empty()) else {
            errors.push(ConfigError::new(
                field,
                "the test launcher must set it to an existing directory under the testkit sandbox",
            ));
            continue;
        };
        let path = std::path::PathBuf::from(path);
        match path.metadata() {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                errors.push(ConfigError::new(field, "must be a directory"));
                continue;
            }
            Err(_) => {
                errors.push(ConfigError::new(
                    field,
                    "must be an existing directory under the testkit sandbox",
                ));
                continue;
            }
        }
        match std::fs::canonicalize(&path) {
            // Strictly under: the sandbox root itself is no home and no data directory, and a
            // canonical path cannot sneak out through a symlink or `..`.
            Ok(canonical)
                if canonical != canonical_root && canonical.starts_with(&canonical_root) => {}
            Ok(_) => errors.push(ConfigError::new(
                field,
                "must lie under the testkit sandbox, not outside it",
            )),
            Err(_) => errors.push(ConfigError::new(
                field,
                "must be resolvable: a dangling symlink is no sandbox",
            )),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(StartupRefusal(errors))
    }
}

fn refused(errors: Vec<ConfigError>) -> Mode {
    let mut errors = errors;
    if errors.is_empty() {
        errors.push(ConfigError::new(
            RUN_MODE,
            "startup was refused for an unnamed configuration error",
        ));
    }
    Mode::Refused(StartupRefusal(errors))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The version sent to providers is a literal in `nr_jsw::env`; it must follow the
    /// repository `package.json`, which is what the original sends.
    #[test]
    fn upstream_version_matches_the_package() {
        assert_eq!(nr_jsw::env::app_version(), build_version());
        assert_ne!(build_version(), "0.0.0");
    }

    /// A production configuration that passes every pure check. The tests point
    /// `NROUTER_STANDALONE_DIR` at a real temporary directory when they need the file checks.
    fn valid() -> BTreeMap<&'static str, String> {
        BTreeMap::from([
            (RUN_MODE, PRODUCTION.to_owned()),
            (NODE_ENV, PRODUCTION.to_owned()),
            (DATA_DIR, "/srv/9router/data".to_owned()),
            (
                JWT_SECRET,
                "9f2c741d8a5e40b6c3d7e1f2894a05b7c6e9d3f18a2b4c5d6e7f8091a2b3c4d5".to_owned(),
            ),
            (
                API_KEY_SECRET,
                "k3p9m2x7q4w1z6t8v5n0b3r6y9u2o5i8a1s4d7g0h3j6l9e2c5f8".to_owned(),
            ),
            (
                MACHINE_ID_SALT,
                "salt-7e4b1c9d2f6a3b8m5n0p4q7r1t3u6v8w0x2y4z5aa9bb8cc7".to_owned(),
            ),
            (INITIAL_PASSWORD, "a-long-initial-password".to_owned()),
        ])
    }

    fn lookup<'a>(map: &'a BTreeMap<&'static str, String>) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| map.get(name).cloned()
    }

    fn set(map: &mut BTreeMap<&'static str, String>, field: &'static str, value: &str) {
        if value.is_empty() {
            map.remove(&field);
        } else {
            map.insert(field, value.to_owned());
        }
    }

    fn messages_of(mode: Mode) -> Vec<String> {
        match mode {
            Mode::Refused(refusal) => refusal.messages(),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn production_of(mode: Mode) -> ProductionConfig {
        match mode {
            Mode::Production(config) => config,
            other => panic!("expected production, got {other:?}"),
        }
    }

    fn temp_standalone() -> (tempfile::TempDir, BTreeMap<&'static str, String>) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join(STANDALONE_ENTRY), "").unwrap();
        std::fs::write(temp.path().join(STANDALONE_SERVER), "").unwrap();
        let mut map = valid();
        set(&mut map, STANDALONE_DIR, &temp.path().to_string_lossy());
        (temp, map)
    }

    fn standalone() -> BTreeMap<&'static str, String> {
        let mut map = valid();
        set(&mut map, RUN_MODE, STANDALONE);
        map
    }

    #[test]
    fn standalone_parses_without_a_node_distribution() {
        let Mode::Standalone(config) = detect(lookup(&standalone())) else {
            panic!("expected standalone");
        };
        assert_eq!(config.data_dir, PathBuf::from("/srv/9router/data"));
        assert_eq!(config.host, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(config.port, DEFAULT_PORT);
    }

    #[test]
    fn standalone_conflicts_with_the_test_launcher() {
        let mut map = standalone();
        set(&mut map, SANDBOX, "1");
        let messages = messages_of(detect(lookup(&map)));
        assert!(messages.iter().any(|m| m.starts_with(SANDBOX)));
    }

    #[test]
    fn standalone_keeps_every_production_refusal() {
        for (field, value) in [
            (NODE_ENV, "development"),
            (DATA_DIR, ""),
            (DATA_DIR, "relative/data"),
            (JWT_SECRET, ""),
            (API_KEY_SECRET, "endpoint-proxy-api-key-secret"),
            (MACHINE_ID_SALT, "short"),
            (INITIAL_PASSWORD, "123456"),
            (HOST, "0.0.0.0"),
            (PORT, "0"),
            (PORT, " 20233"),
            (FALLBACK_LOG, "/tmp/log"),
            (FALLBACK_JOURNAL, "/tmp/journal"),
        ] {
            let mut map = standalone();
            set(&mut map, field, value);
            let messages = messages_of(detect(lookup(&map)));
            assert!(
                messages.iter().any(|m| m.starts_with(field)),
                "{field} must be refused: {messages:?}"
            );
        }
    }

    #[test]
    fn only_standalone_starts_without_an_initial_password() {
        let mut map = standalone();
        map.remove(INITIAL_PASSWORD);
        assert!(matches!(detect(lookup(&map)), Mode::Standalone(_)));
        set(&mut map, RUN_MODE, PRODUCTION);
        let messages = messages_of(detect(lookup(&map)));
        assert!(messages.iter().any(|m| m.starts_with(INITIAL_PASSWORD)));
    }

    #[test]
    fn the_build_version_is_embedded() {
        assert_ne!(build_version(), "0.0.0");
        assert!(BUILD_PACKAGE.contains(&format!("\"version\": \"{}\"", build_version())));
    }

    #[test]
    fn without_an_explicit_mode_startup_is_refused() {
        let refused = messages_of(detect(|_| None));
        assert!(refused.iter().any(|m| m.contains(RUN_MODE)));
        assert!(refused.iter().any(|m| m.contains(SANDBOX)));

        // Only the value `1` marks the test launcher: any other value is not a mode.
        let mut map = BTreeMap::new();
        set(&mut map, SANDBOX, "0");
        assert!(
            messages_of(detect(lookup(&map)))
                .iter()
                .any(|m| m.contains(RUN_MODE))
        );
    }

    #[test]
    fn the_test_launcher_is_recognized_only_through_the_sandbox_value_1() {
        let mut map = BTreeMap::new();
        set(&mut map, SANDBOX, "1");
        assert!(matches!(detect(lookup(&map)), Mode::Test));

        for not_one in ["true", "yes", "2", ""] {
            set(&mut map, SANDBOX, not_one);
            assert!(
                matches!(detect(lookup(&map)), Mode::Refused(_)),
                "FRONT_DOOR_SHARED_SANDBOX={not_one:?} must not start the test launcher"
            );
        }

        // An empty NROUTER_RUN_MODE is no mode at all.
        let mut map = BTreeMap::new();
        set(&mut map, SANDBOX, "1");
        set(&mut map, RUN_MODE, "");
        assert!(matches!(detect(lookup(&map)), Mode::Test));
    }

    #[test]
    fn production_and_the_test_launcher_are_rejected_together() {
        let (_, mut map) = temp_standalone();
        set(&mut map, SANDBOX, "1");
        let messages = messages_of(detect(lookup(&map)));
        assert!(messages.iter().any(|m| m.contains(SANDBOX)));
        assert!(messages.iter().any(|m| m.contains(RUN_MODE)));
    }

    #[test]
    fn an_unknown_mode_value_is_refused_without_echoing_it() {
        let (_, mut map) = temp_standalone();
        // Values that are not a substring of any fixed wording, so a `contains` check really
        // proves the value itself is not echoed.
        for value in ["staging", "dev", "PRODUCTION", "Production", "run-mode"] {
            set(&mut map, RUN_MODE, value);
            let messages = messages_of(detect(lookup(&map)));
            assert!(messages.iter().any(|m| m.contains(RUN_MODE)));
            assert!(
                !messages.iter().any(|m| m.contains(value)),
                "the refusal must not echo the mode value {value:?}"
            );
        }
    }

    #[test]
    fn a_full_production_configuration_parses_with_the_defaults() {
        let (temp, map) = temp_standalone();
        let config = production_of(detect(lookup(&map)));
        assert_eq!(config.data_dir, PathBuf::from("/srv/9router/data"));
        assert_eq!(config.standalone_dir, temp.path());
        assert_eq!(config.host, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(config.port, DEFAULT_PORT);
    }

    #[test]
    fn every_missing_production_field_is_named() {
        let mut map = BTreeMap::new();
        set(&mut map, RUN_MODE, PRODUCTION);
        let messages = messages_of(detect(lookup(&map)));
        for field in [
            NODE_ENV,
            DATA_DIR,
            STANDALONE_DIR,
            JWT_SECRET,
            API_KEY_SECRET,
            MACHINE_ID_SALT,
            INITIAL_PASSWORD,
        ] {
            assert!(
                messages.iter().any(|m| m.contains(field)),
                "no refusal names {field}: {messages:?}"
            );
        }
    }

    #[test]
    fn paths_must_be_absolute_and_nonempty() {
        let (_, mut map) = temp_standalone();
        set(&mut map, DATA_DIR, "relative/data");
        let messages = messages_of(detect(lookup(&map)));
        assert!(
            messages
                .iter()
                .any(|m| m.contains(DATA_DIR) && m.contains("absolute"))
        );

        let (_, mut map) = temp_standalone();
        set(&mut map, STANDALONE_DIR, "relative/standalone");
        assert!(
            messages_of(detect(lookup(&map)))
                .iter()
                .any(|m| m.contains(STANDALONE_DIR) && m.contains("absolute"))
        );

        let (_, mut map) = temp_standalone();
        set(&mut map, DATA_DIR, "");
        assert!(
            messages_of(detect(lookup(&map)))
                .iter()
                .any(|m| m.contains(DATA_DIR))
        );
    }

    #[test]
    fn the_standalone_dir_must_hold_the_server_files() {
        let temp = tempfile::tempdir().unwrap();
        let mut map = valid();
        set(&mut map, STANDALONE_DIR, &temp.path().to_string_lossy());
        let messages = messages_of(detect(lookup(&map)));
        assert!(messages.iter().any(|m| m.contains(STANDALONE_ENTRY)));
        assert!(messages.iter().any(|m| m.contains(STANDALONE_SERVER)));

        std::fs::write(temp.path().join(STANDALONE_ENTRY), "").unwrap();
        let messages = messages_of(detect(lookup(&map)));
        assert!(!messages.iter().any(|m| m.contains(STANDALONE_ENTRY)));
        assert!(messages.iter().any(|m| m.contains(STANDALONE_SERVER)));
    }

    #[test]
    fn test_and_default_secrets_are_rejected_without_echoing_the_value() {
        for (field, value) in [
            (JWT_SECRET, "change-me-to-a-long-random-secret"),
            (API_KEY_SECRET, "endpoint-proxy-api-key-secret"),
            (MACHINE_ID_SALT, "endpoint-proxy-salt"),
            (INITIAL_PASSWORD, "123456"),
            (INITIAL_PASSWORD, "change-me"),
            (JWT_SECRET, "TEST-JWT-ONLY-000000000000000000000000"),
            (API_KEY_SECRET, "TEST-API-SECRET-ONLY"),
            (MACHINE_ID_SALT, "TEST-SALT-ONLY"),
            (INITIAL_PASSWORD, "TEST-PASSWORD-ONLY"),
            (INITIAL_PASSWORD, "my-test-password"),
            (JWT_SECRET, &format!("{}-TEST-", "x".repeat(SECRET_LEN))),
        ] {
            let (_guard, mut map) = temp_standalone();
            set(&mut map, field, value);
            let messages = messages_of(detect(lookup(&map)));
            assert!(
                messages.iter().any(|m| m.starts_with(field)),
                "{field}={value:?} must be refused"
            );
            assert!(
                !messages.iter().any(|m| m.contains(value)),
                "the refusal of {field} must not echo the value"
            );
        }
    }

    #[test]
    fn short_secrets_are_rejected() {
        for (field, min_len) in [
            (JWT_SECRET, SECRET_LEN),
            (API_KEY_SECRET, SECRET_LEN),
            (MACHINE_ID_SALT, SECRET_LEN),
            (INITIAL_PASSWORD, PASSWORD_LEN),
        ] {
            let (_guard, mut map) = temp_standalone();
            set(&mut map, field, &"s".repeat(min_len - 1));
            assert!(
                messages_of(detect(lookup(&map)))
                    .iter()
                    .any(|m| m.starts_with(field))
            );

            // At the minimum length a varied value is accepted; one repeated character is a
            // rejection of its own (see the dedicated test below).
            let (_guard, mut map) = temp_standalone();
            set(&mut map, field, &"ab".repeat(min_len / 2));
            assert!(
                matches!(detect(lookup(&map)), Mode::Production(_)),
                "{field} at exactly {min_len} varied characters must be accepted"
            );
        }
    }

    #[test]
    fn whitespace_only_and_repeated_character_secrets_are_rejected() {
        for (field, min_len) in [
            (JWT_SECRET, SECRET_LEN),
            (API_KEY_SECRET, SECRET_LEN),
            (MACHINE_ID_SALT, SECRET_LEN),
            (INITIAL_PASSWORD, PASSWORD_LEN),
        ] {
            // Only whitespace: long enough to pass the length check, still no secret.
            let (_guard, mut map) = temp_standalone();
            set(&mut map, field, &" ".repeat(min_len + 8));
            assert!(
                messages_of(detect(lookup(&map)))
                    .iter()
                    .any(|m| m.starts_with(field) && m.contains("whitespace")),
                "{field} of only spaces must be refused"
            );

            // One character repeated: an obvious placeholder, not a secret.
            let (_guard, mut map) = temp_standalone();
            set(&mut map, field, &"q".repeat(min_len + 8));
            let messages = messages_of(detect(lookup(&map)));
            assert!(
                messages
                    .iter()
                    .any(|m| m.starts_with(field) && m.contains("repeated")),
                "{field} of one repeated character must be refused: {messages:?}"
            );

            // Alternating characters at the same length are accepted.
            let (_guard, mut map) = temp_standalone();
            set(&mut map, field, &"ab".repeat(min_len / 2));
            assert!(
                matches!(detect(lookup(&map)), Mode::Production(_)),
                "{field} of alternating characters must be accepted"
            );
        }
    }

    #[test]
    fn production_refuses_the_fallback_log_and_the_replay_journal() {
        let (_guard, mut map) = temp_standalone();
        set(&mut map, FALLBACK_LOG, "/tmp/never-created-fallbacks.log");
        let messages = messages_of(detect(lookup(&map)));
        assert!(messages.iter().any(|m| m.contains(FALLBACK_LOG)));
        assert!(
            !messages.iter().any(|m| m.contains("/tmp")),
            "the refusal must not echo the value"
        );

        set(&mut map, FALLBACK_LOG, "");
        set(
            &mut map,
            FALLBACK_JOURNAL,
            "/tmp/never-created-journal.jsonl",
        );
        let messages = messages_of(detect(lookup(&map)));
        assert!(messages.iter().any(|m| m.contains(FALLBACK_JOURNAL)));
        assert!(!messages.iter().any(|m| m.contains("/tmp")));

        // An empty value records nothing (the journal writer ignores it), so it is no refusal.
        set(&mut map, FALLBACK_JOURNAL, "");
        assert!(matches!(detect(lookup(&map)), Mode::Production(_)));

        // Neither set: the normal production environment.
        let (_guard, map) = temp_standalone();
        assert!(matches!(detect(lookup(&map)), Mode::Production(_)));
    }

    #[test]
    fn the_sandbox_paths_must_be_canonical_existing_directories_under_the_scratch_root() {
        let temp = tempfile::tempdir().unwrap();
        let scratch = temp.path().join("front-door");
        std::fs::create_dir_all(scratch.join("home-1")).unwrap();
        std::fs::create_dir_all(scratch.join("data-1")).unwrap();
        std::fs::write(scratch.join("current.json"), "").unwrap();

        let sandbox = |home: &str, data: &str| {
            let map = BTreeMap::from([(HOME, home.to_owned()), (DATA_DIR, data.to_owned())]);
            let lookup = move |name: &str| map.get(name).cloned().map(std::ffi::OsString::from);
            validate_sandbox(&lookup, &scratch)
        };
        let home = scratch.join("home-1");
        let data = scratch.join("data-1");
        assert!(sandbox(home.to_str().unwrap(), data.to_str().unwrap()).is_ok());

        // The launcher's sequence, plus a redundant `..`: canonicalization absorbs it.
        let dotted = scratch.join("home-1").join("..").join("home-1");
        assert!(sandbox(dotted.to_str().unwrap(), data.to_str().unwrap()).is_ok());

        // A missing directory is refused before any database opens.
        let missing = sandbox(
            scratch.join("home-404").to_str().unwrap(),
            data.to_str().unwrap(),
        );
        assert!(
            missing
                .unwrap_err()
                .messages()
                .iter()
                .any(|m| m.contains(HOME))
        );

        // A file in the place of a directory is refused.
        let file = sandbox(
            home.to_str().unwrap(),
            scratch.join("current.json").to_str().unwrap(),
        );
        assert!(
            file.unwrap_err()
                .messages()
                .iter()
                .any(|m| m.contains(DATA_DIR))
        );

        // Unset or empty variables are refused.
        for (empty_home, empty_data) in [("", data.to_str().unwrap()), (home.to_str().unwrap(), "")]
        {
            let refused = sandbox(empty_home, empty_data).unwrap_err();
            assert!(
                refused
                    .messages()
                    .iter()
                    .any(|m| m.contains(HOME) || m.contains(DATA_DIR))
            );
        }

        // A symlink leading outside the sandbox is refused; into it, accepted.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path(), scratch.join("escape")).unwrap();
            let escaped = sandbox(
                scratch.join("escape").to_str().unwrap(),
                data.to_str().unwrap(),
            );
            assert!(
                escaped
                    .unwrap_err()
                    .messages()
                    .iter()
                    .any(|m| m.contains(HOME))
            );

            std::os::unix::fs::symlink(home.clone(), scratch.join("inside")).unwrap();
            assert!(
                sandbox(
                    scratch.join("inside").to_str().unwrap(),
                    data.to_str().unwrap()
                )
                .is_ok()
            );
        }

        // The sandbox root itself is neither a home nor a data directory.
        let root = sandbox(scratch.to_str().unwrap(), data.to_str().unwrap());
        assert!(
            root.unwrap_err()
                .messages()
                .iter()
                .any(|m| m.contains(HOME))
        );

        // A missing scratch root refuses the start (a bare sandbox marker without the launcher).
        let nowhere = validate_sandbox(&|_| None, &temp.path().join("front-door-nothing"));
        assert!(
            nowhere
                .unwrap_err()
                .messages()
                .iter()
                .any(|m| m.contains(SANDBOX))
        );
    }

    #[test]
    fn node_env_is_required_from_the_caller() {
        for value in ["", "development", "PRODUCTION"] {
            let (_guard, mut map) = temp_standalone();
            set(&mut map, NODE_ENV, value);
            let messages = messages_of(detect(lookup(&map)));
            assert!(messages.iter().any(|m| m.contains(NODE_ENV)));
            if !value.is_empty() {
                assert!(!messages.iter().any(|m| m.contains(value)));
            }
        }
    }

    #[test]
    fn host_defaults_to_loopback_and_refuses_wider_binds() {
        let (_guard, map) = temp_standalone();
        assert_eq!(
            production_of(detect(lookup(&map))).host,
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );

        for (host, expected) in [
            ("127.0.0.1", Some(IpAddr::V4(Ipv4Addr::LOCALHOST))),
            ("::1", Some(IpAddr::V6("::1".parse().unwrap()))),
            ("127.5.5.5", Some(IpAddr::V4("127.5.5.5".parse().unwrap()))),
            ("0.0.0.0", None),
            ("localhost", None),
            ("", Some(IpAddr::V4(Ipv4Addr::LOCALHOST))),
            ("no address", None),
        ] {
            let (_guard, mut map) = temp_standalone();
            set(&mut map, HOST, host);
            match expected {
                Some(expected) => assert_eq!(production_of(detect(lookup(&map))).host, expected),
                None => assert!(
                    messages_of(detect(lookup(&map)))
                        .iter()
                        .any(|m| m.starts_with(HOST)),
                    "HOST={host:?} must be refused"
                ),
            }
        }
    }

    #[test]
    fn port_defaults_to_production_and_parses_strictly() {
        let (_guard, map) = temp_standalone();
        assert_eq!(production_of(detect(lookup(&map))).port, DEFAULT_PORT);

        let (_guard, mut map) = temp_standalone();
        set(&mut map, PORT, "20233");
        assert_eq!(production_of(detect(lookup(&map))).port, 20233);

        let (_guard, mut map) = temp_standalone();
        set(&mut map, PORT, "");
        assert_eq!(production_of(detect(lookup(&map))).port, DEFAULT_PORT);

        for bad in ["0", "-1", "abc", "65536", " 20233", "20233 "] {
            let (_guard, mut map) = temp_standalone();
            set(&mut map, PORT, bad);
            assert!(
                messages_of(detect(lookup(&map)))
                    .iter()
                    .any(|m| m.starts_with(PORT)),
                "PORT={bad:?} must be refused"
            );
        }
    }
}
