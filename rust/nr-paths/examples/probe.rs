//! Rust side of the A2 differential harness (`rust/testkit/a2-diff.mjs`).
//!
//! Usage: `probe '<ops-json>'`, with HOME / DATA_DIR / MACHINE_ID_SALT from the environment.
//! Prints `{"results":[{"ok":..}|{"err":{"code":..,"name":..}}, ...]}` on stdout, one entry
//! per op; warnings go to stderr as bare message lines, like `console.warn`.
use std::io;

use nr_paths::machine_id::is_browser;
use nr_paths::{DbPaths, Host, MachineIdentity, OsseMachineId, get_data_dir};
use serde_json::{Value, json};

/// The Node `code` of an OS error, for the errors these modules can meet.
fn errno_code(e: &io::Error) -> Value {
    let code = match e.raw_os_error() {
        Some(1) => "EPERM",
        Some(2) => "ENOENT",
        Some(13) => "EACCES",
        Some(17) => "EEXIST",
        Some(20) => "ENOTDIR",
        Some(21) => "EISDIR",
        Some(30) => "EROFS",
        _ => return Value::Null,
    };
    json!(code)
}

fn err(e: &io::Error) -> Value {
    json!({"err": {"code": errno_code(e), "name": "Error"}})
}

fn salt(op: &Value) -> Option<String> {
    op.get("salt").and_then(Value::as_str).map(str::to_owned)
}

fn main() {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_target(false)
        .with_level(false)
        .without_time()
        .with_ansi(false)
        .init();

    let ops: Vec<Value> = std::env::args()
        .nth(1)
        .and_then(|a| serde_json::from_str(&a).ok())
        .unwrap_or_default();
    let host = Host::current();
    let mut data_dir: Option<String> = None;
    let mut ids: Option<MachineIdentity> = None;
    let osse = OsseMachineId::new(host.clone());
    let mut results = Vec::new();

    for op in &ops {
        let name = op.get("op").and_then(Value::as_str).unwrap_or("");
        if name == "init" {
            match get_data_dir(&host) {
                Ok(dir) => {
                    ids = Some(MachineIdentity::new(host.clone(), &dir));
                    data_dir = Some(dir);
                    results.push(json!({"ok": null}));
                }
                Err(e) => {
                    results.push(err(&e));
                    break;
                }
            }
            continue;
        }
        let (Some(dir), Some(ids)) = (data_dir.as_deref(), ids.as_ref()) else {
            results.push(json!({"err": {"code": "NO_INIT", "name": "Error"}}));
            continue;
        };
        let result = match name {
            "paths" => {
                let p = DbPaths::new(&host, dir);
                json!({"ok": {
                    "DATA_DIR": p.data_dir, "DB_DIR": p.db_dir, "DATA_FILE": p.data_file,
                    "BACKUPS_DIR": p.backups_dir,
                    "LEGACY_FILES": {
                        "main": p.legacy_files.main, "usage": p.legacy_files.usage,
                        "disabled": p.legacy_files.disabled, "details": p.legacy_files.details,
                    },
                }})
            }
            "ensureDirs" => match DbPaths::new(&host, dir).ensure_dirs() {
                Ok(()) => json!({"ok": null}),
                Err(e) => err(&e),
            },
            "consistent" => match ids.get_consistent_machine_id(salt(op).as_deref()) {
                Ok(v) => json!({"ok": v}),
                Err(e) => err(&e),
            },
            "raw" => json!({"ok": ids.get_raw_machine_id()}),
            "machine" => match ids.get_machine_id() {
                Ok(v) => json!({"ok": v}),
                Err(e) => err(&e),
            },
            "osse" => json!({"ok": osse.get_consistent_machine_id(salt(op).as_deref())}),
            "isBrowser" => json!({"ok": is_browser()}),
            _ => json!({"err": {"code": "UNKNOWN_OP", "name": "Error"}}),
        };
        results.push(result);
    }
    println!("{}", json!({ "results": results }));
}
