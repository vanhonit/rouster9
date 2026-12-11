//! `src/lib/db/migrate.js` + `migrations/`: versioned migrations, additive schema sync, and the
//! one-time import of the legacy JSON files. Ported statement by statement, bugs included
//! (ADR-020): for example the pre-schema backup fails on `CREATE TABLE IF NOT EXISTS` DDL and is
//! then only warned about, exactly as the original does.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::adapter::Adapter;
use crate::backup::{backup_db_lite, backup_file, make_backup_dir, prune_old_backups};
use crate::clock::Clock;
use crate::error::{Error, Result};
use crate::helpers::{get_meta_sync, set_meta_sync, stringify_json};
use crate::js;
use crate::schema::{SCHEMA_VERSION, TABLES, build_create_table_sql};

/// migrate.js:12
pub const MIGRATED_MARKER_NAME: &str = ".migrated-from-json";

/// The files and folders migrate.js and backup.js read, derived from `DATA_DIR`.
pub struct MigratePaths {
    pub db_dir: String,
    pub backups_dir: String,
    /// `LEGACY_FILES`: main, usage, disabled, details.
    pub legacy: [String; 4],
    pub migrated_marker: String,
}

impl MigratePaths {
    pub fn new(host: &nr_paths::Host, data_dir: &str) -> Self {
        let paths = nr_paths::DbPaths::new(host, data_dir);
        Self {
            db_dir: paths.db_dir.clone(),
            backups_dir: paths.backups_dir.clone(),
            legacy: [
                paths.legacy_files.main,
                paths.legacy_files.usage,
                paths.legacy_files.disabled,
                paths.legacy_files.details,
            ],
            migrated_marker: host.join(&[&paths.db_dir, MIGRATED_MARKER_NAME]),
        }
    }
}

/// A versioned migration (`migrations/index.js`).
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub up: fn(&Adapter) -> Result<()>,
}

/// migrations/001-initial.js
fn m001_initial(db: &Adapter) -> Result<()> {
    for (name, def) in TABLES {
        db.exec(&build_create_table_sql(name, def))?;
        for idx in def.indexes {
            db.exec(idx)?;
        }
    }
    Ok(())
}

/// `MIGRATIONS`, sorted by version.
pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    name: "initial",
    up: m001_initial,
}];

/// migrations/index.js:7-9 `latestVersion()`.
fn latest_version() -> i64 {
    MIGRATIONS.last().map_or(0, |m| m.version)
}

fn io_error(e: std::io::Error) -> Error {
    Error::from(e)
}

/// `parseInt(x, 10) || 0` on a value read from `_meta`.
fn version_number(v: &Value) -> i64 {
    let s = js::to_string(v);
    let t = js::trim(&s);
    let (sign, rest) = match t.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return 0;
    }
    sign * digits.parse::<i64>().unwrap_or(0)
}

/// migrate.js:41-44 `readJsonSafe`: `None` when the file is missing or unparsable.
fn read_json_safe(file: &str) -> Option<Value> {
    if !Path::new(file).exists() {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    serde_json::from_str(&text).ok()
}

/// migrate.js:46-54 `isFreshDb`: errors count as fresh. Read through the adapter like the
/// original, so the trace shows it.
fn is_fresh_db(db: &Adapter) -> bool {
    match db.get("SELECT COUNT(*) as c FROM _meta", &[]) {
        Ok(Some(row)) => row.get("c").and_then(Value::as_i64).unwrap_or(0) == 0,
        _ => true,
    }
}

/// migrate.js:57-76 `runVersionedMigrations`.
fn run_versioned_migrations(db: &Adapter) -> Result<(usize, i64, i64)> {
    // Bootstrap _meta first so we can read schemaVersion
    db.exec(&build_create_table_sql(
        "_meta",
        crate::schema::meta_table_def(),
    ))?;

    let current = version_number(&get_meta_sync(
        db,
        "schemaVersion",
        &Value::String("0".into()),
    )?);
    let target = latest_version();
    if current >= target {
        return Ok((0, current, current));
    }
    let pending: Vec<&Migration> = MIGRATIONS.iter().filter(|m| m.version > current).collect();
    let mut last_applied = current;
    for m in &pending {
        db.transaction(|db| {
            (m.up)(db)?;
            set_meta_sync(db, "schemaVersion", &Value::Number(m.version.into()))
        })?;
        last_applied = m.version;
        tracing::info!(
            "{}",
            format!("[DB][migrate] applied #{} {}", m.version, m.name)
        );
    }
    Ok((pending.len(), current, last_applied))
}

/// migrate.js:89-94 `.replace(/PRIMARY KEY( AUTOINCREMENT)?/i, "").replace(/UNIQUE/i, "").trim()`
fn safe_column_def(col_def: &str) -> String {
    let removed_pk =
        replace_first_ascii_ci(col_def, &["PRIMARY KEY", "PRIMARY KEY AUTOINCREMENT"], "");
    let removed_unique = replace_first_ascii_ci(&removed_pk, &["UNIQUE"], "");
    js::trim(&removed_unique).to_string()
}

/// The first match among `patterns` (longest first), ASCII case-insensitive.
fn replace_first_ascii_ci(s: &str, patterns: &[&str], with: &str) -> String {
    let hay = s.as_bytes();
    for pat in patterns {
        let p = pat.as_bytes();
        if hay.len() < p.len() {
            continue;
        }
        for i in 0..=hay.len() - p.len() {
            if hay[i..i + p.len()].eq_ignore_ascii_case(p) {
                return format!("{}{}{}", &s[..i], with, &s[i + p.len()..]);
            }
        }
    }
    s.to_string()
}

/// migrate.js:79-109 `syncSchemaFromTables`: add missing tables, columns and indexes.
fn sync_schema_from_tables(db: &Adapter) -> Result<()> {
    for (table_name, def) in TABLES {
        db.exec(&build_create_table_sql(table_name, def))?;

        let existing = db.all(&format!("PRAGMA table_info({table_name})"), &[])?;
        let existing_names: Vec<String> = existing
            .iter()
            .filter_map(|r| r.get("name").and_then(Value::as_str).map(Into::into))
            .collect();
        for (col_name, col_def) in def.columns {
            if existing_names.iter().any(|n| n == col_name) {
                continue;
            }
            let safe = safe_column_def(col_def);
            match db.exec(&format!(
                "ALTER TABLE {table_name} ADD COLUMN {col_name} {safe}"
            )) {
                Ok(()) => {
                    tracing::info!("{}", format!("[DB][sync] +column {table_name}.{col_name}"));
                }
                Err(e) => {
                    tracing::warn!(
                        "{}",
                        format!(
                            "[DB][sync] add column {table_name}.{col_name} failed: {}",
                            e.message()
                        )
                    );
                }
            }
        }
        for idx in def.indexes {
            let _ = db.exec(idx);
        }
    }
    Ok(())
}

/// migrate.js:19-25 `MigrationAborted`.
fn migration_aborted(message: String, dropped: Vec<Value>) -> Error {
    Error::named(
        "MigrationAborted",
        message,
        json!({ "droppedRows": dropped }),
    )
}

/// migrate.js:28-39 `importWithAssertion`: insert row by row, collect failures, then assert the
/// table's row count.
fn import_with_assertion(
    db: &Adapter,
    table: &str,
    rows: &[Value],
    mut insert: impl FnMut(&Value) -> Result<()>,
    mut row_meta: impl FnMut(&Value) -> Result<Value>,
) -> Result<()> {
    let mut dropped = Vec::new();
    for row in rows {
        if let Err(e) = insert(row) {
            dropped.push(js::spread(
                &row_meta(row)?,
                &json!({ "reason": e.message() }),
            ));
        }
    }
    let inserted = db
        .get(&format!("SELECT COUNT(*) as c FROM {table}"), &[])?
        .and_then(|r| r.get("c").cloned())
        .and_then(|c| c.as_i64())
        .unwrap_or(0);
    if inserted != rows.len() as i64 {
        // `console.warn(message, dropped)`: the second argument is the array of dropped rows.
        let dropped_text = js::to_json_text(&Value::Array(dropped.clone()));
        tracing::warn!(
            extra = %dropped_text,
            "{}",
            format!(
                "[DB][migrate] {table} row-count mismatch: expected {}, got {inserted}. Dropped:",
                rows.len()
            )
        );
        return Err(migration_aborted(
            format!(
                "{table} row-count mismatch: expected {}, got {inserted}",
                rows.len()
            ),
            dropped,
        ));
    }
    Ok(())
}

/// `x || fallback`: a JS falsy value (`0`, `""`, `null`, `undefined`, `false`, `NaN`) falls back.
fn value_or(v: &Value, fallback: impl FnOnce() -> Value) -> Value {
    if js::truthy(v) { v.clone() } else { fallback() }
}

/// `x ?? null`: only `undefined` becomes `null`.
fn null_if_undefined(v: Value) -> Value {
    if v.is_null() || js::is_undefined(&v) {
        Value::Null
    } else {
        v
    }
}

/// `x.key`: the TypeError V8 throws when `x` is `null` or `undefined`; the property otherwise
/// (the `undefined` marker when it is missing).
fn read_prop(v: &Value, key: &str) -> Result<Value> {
    if v.is_null() || js::is_undefined(v) {
        let what = if v.is_null() { "null" } else { "undefined" };
        return Err(Error::named(
            "TypeError",
            format!("Cannot read properties of {what} (reading '{key}')"),
            json!({}),
        ));
    }
    Ok(js::get_undefined(v, key))
}

/// `const rows = data.<table> || []`, handed to `importWithAssertion`, which does
/// `for (const row of rows)`: a falsy value gives no rows, a string its characters, anything
/// else that is not an array throws `TypeError: rows is not iterable`.
fn table_rows(data: &Value, table: &str) -> Result<Vec<Value>> {
    let value = js::get(data, table);
    if !js::truthy(value) {
        return Ok(Vec::new());
    }
    js::for_of("rows", value)
}

/// `for (const x of data.<table> || [])`, written inline: the same, except that the TypeError
/// names the type of the value (`object is not iterable (...)`), see `js::for_of_value`.
fn inline_rows(data: &Value, table: &str) -> Result<Vec<Value>> {
    let value = js::get(data, table);
    if !js::truthy(value) {
        return Ok(Vec::new());
    }
    js::for_of_value(value)
}

/// migrate.js:112-170 `importLegacyMain`.
fn import_legacy_main(db: &Adapter, data: &Value, clock: &dyn Clock) -> Result<()> {
    if !(data.is_object() || data.is_array()) {
        return Ok(());
    }
    let now = || Value::String(js::iso_string(clock.new_date()));
    if js::truthy(js::get(data, "settings")) {
        db.run(
            "INSERT INTO settings(id, data) VALUES(1, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            &[stringify_json(js::get(data, "settings"))],
        )?;
    }

    import_with_assertion(
        db,
        "providerConnections",
        &table_rows(data, "providerConnections")?,
        |row| {
            let (c, rest) = js::destructure(
                "c",
                row,
                &[
                    "id",
                    "provider",
                    "authType",
                    "name",
                    "email",
                    "priority",
                    "isActive",
                    "createdAt",
                    "updatedAt",
                ],
            )?;
            db.run(
                "INSERT OR REPLACE INTO providerConnections(id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    c[0].clone(),
                    c[1].clone(),
                    value_or(&c[2], || json!("oauth")),
                    value_or(&c[3], || Value::Null),
                    value_or(&c[4], || Value::Null),
                    value_or(&c[5], || Value::Null),
                    if c[6] == Value::Bool(false) {
                        json!(0)
                    } else {
                        json!(1)
                    },
                    stringify_json(&rest),
                    value_or(&c[7], now),
                    value_or(&c[8], now),
                ],
            )?;
            Ok(())
        },
        // `(c) => ({ id: c.id ?? null, provider: c.provider ?? null, name: c.name ?? null })`
        |c| {
            Ok(json!({
                "id": null_if_undefined(read_prop(c, "id")?),
                "provider": null_if_undefined(read_prop(c, "provider")?),
                "name": null_if_undefined(read_prop(c, "name")?),
            }))
        },
    )?;

    import_with_assertion(
        db,
        "providerNodes",
        &table_rows(data, "providerNodes")?,
        |row| {
            let (n, rest) =
                js::destructure("n", row, &["id", "type", "name", "createdAt", "updatedAt"])?;
            db.run(
                "INSERT OR REPLACE INTO providerNodes(id, type, name, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[
                    n[0].clone(),
                    value_or(&n[1], || Value::Null),
                    value_or(&n[2], || Value::Null),
                    stringify_json(&rest),
                    value_or(&n[3], now),
                    value_or(&n[4], now),
                ],
            )?;
            Ok(())
        },
        // `(n) => ({ id: n.id ?? null, type: n.type ?? null, name: n.name ?? null })`
        |n| {
            Ok(json!({
                "id": null_if_undefined(read_prop(n, "id")?),
                "type": null_if_undefined(read_prop(n, "type")?),
                "name": null_if_undefined(read_prop(n, "name")?),
            }))
        },
    )?;

    import_with_assertion(
        db,
        "proxyPools",
        &table_rows(data, "proxyPools")?,
        |row| {
            let (p, rest) = js::destructure(
                "p",
                row,
                &["id", "isActive", "testStatus", "createdAt", "updatedAt"],
            )?;
            db.run(
                "INSERT OR REPLACE INTO proxyPools(id, isActive, testStatus, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[
                    p[0].clone(),
                    if p[1] == Value::Bool(false) {
                        json!(0)
                    } else {
                        json!(1)
                    },
                    value_or(&p[2], || json!("unknown")),
                    stringify_json(&rest),
                    value_or(&p[3], now),
                    value_or(&p[4], now),
                ],
            )?;
            Ok(())
        },
        // `(p) => ({ id: p.id ?? null })`
        |p| Ok(json!({ "id": null_if_undefined(read_prop(p, "id")?) })),
    )?;

    import_with_assertion(
        db,
        "apiKeys",
        &table_rows(data, "apiKeys")?,
        |k| {
            db.run(
                "INSERT OR REPLACE INTO apiKeys(id, key, name, machineId, isActive, createdAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[
                    read_prop(k, "id")?,
                    read_prop(k, "key")?,
                    value_or(&read_prop(k, "name")?, || Value::Null),
                    value_or(&read_prop(k, "machineId")?, || Value::Null),
                    if read_prop(k, "isActive")? == Value::Bool(false) {
                        json!(0)
                    } else {
                        json!(1)
                    },
                    value_or(&read_prop(k, "createdAt")?, now),
                ],
            )?;
            Ok(())
        },
        // `(k) => ({ id: k.id ?? null, name: k.name ?? null })`
        |k| {
            Ok(json!({
                "id": null_if_undefined(read_prop(k, "id")?),
                "name": null_if_undefined(read_prop(k, "name")?),
            }))
        },
    )?;

    import_with_assertion(
        db,
        "combos",
        &table_rows(data, "combos")?,
        |c| {
            db.run(
                "INSERT OR REPLACE INTO combos(id, name, kind, models, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[
                    read_prop(c, "id")?,
                    read_prop(c, "name")?,
                    value_or(&read_prop(c, "kind")?, || Value::Null),
                    stringify_json(&value_or(&read_prop(c, "models")?, || json!([]))),
                    value_or(&read_prop(c, "createdAt")?, now),
                    value_or(&read_prop(c, "updatedAt")?, now),
                ],
            )?;
            Ok(())
        },
        // `(c) => ({ id: c.id ?? null, name: c.name ?? null })`
        |c| {
            Ok(json!({
                "id": null_if_undefined(read_prop(c, "id")?),
                "name": null_if_undefined(read_prop(c, "name")?),
            }))
        },
    )?;

    for (alias, model) in js::entries(&value_or(js::get(data, "modelAliases"), || json!({}))) {
        db.run(
            "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('modelAliases', ?, ?)",
            &[Value::from(alias), stringify_json(&model)],
        )?;
    }
    for m in inline_rows(data, "customModels")? {
        let key = format!(
            "{}|{}|{}",
            js::to_string(&read_prop(&m, "providerAlias")?),
            js::to_string(&read_prop(&m, "id")?),
            js::to_string(&value_or(&read_prop(&m, "type")?, || json!("llm")))
        );
        db.run(
            "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('customModels', ?, ?)",
            &[Value::from(key), stringify_json(&m)],
        )?;
    }
    for (tool, mappings) in js::entries(&value_or(js::get(data, "mitmAlias"), || json!({}))) {
        db.run(
            "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('mitmAlias', ?, ?)",
            &[
                Value::from(tool),
                stringify_json(&value_or(&mappings, || json!({}))),
            ],
        )?;
    }
    for (provider, models) in js::entries(&value_or(js::get(data, "pricing"), || json!({}))) {
        db.run(
            "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('pricing', ?, ?)",
            &[
                Value::from(provider),
                stringify_json(&value_or(&models, || json!({}))),
            ],
        )?;
    }
    Ok(())
}

/// migrate.js:172-196 `importLegacyUsage`.
fn import_legacy_usage(db: &Adapter, data: &Value, clock: &dyn Clock) -> Result<()> {
    if !(data.is_object() || data.is_array()) {
        return Ok(());
    }
    let now = || Value::String(js::iso_string(clock.new_date()));
    for e in inline_rows(data, "history")? {
        // `const t = e.tokens || {}` is the first read of the entry.
        let t = value_or(&read_prop(&e, "tokens")?, || json!({}));
        // `t.prompt_tokens || t.input_tokens || 0` and the completion variant.
        let first = |keys: &[&str]| -> Value {
            for key in keys {
                let value = js::get(&t, key);
                if js::truthy(value) {
                    return value.clone();
                }
            }
            json!(0)
        };
        db.run(
            "INSERT INTO usageHistory(timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, status, tokens, meta) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                value_or(&read_prop(&e, "timestamp")?, now),
                value_or(&read_prop(&e, "provider")?, || Value::Null),
                value_or(&read_prop(&e, "model")?, || Value::Null),
                value_or(&read_prop(&e, "connectionId")?, || Value::Null),
                value_or(&read_prop(&e, "apiKey")?, || Value::Null),
                value_or(&read_prop(&e, "endpoint")?, || Value::Null),
                first(&["prompt_tokens", "input_tokens"]),
                first(&["completion_tokens", "output_tokens"]),
                value_or(&read_prop(&e, "cost")?, || json!(0)),
                value_or(&read_prop(&e, "status")?, || json!("ok")),
                stringify_json(&t),
                stringify_json(&json!({})),
            ],
        )?;
    }
    for (date_key, day) in js::entries(&value_or(js::get(data, "dailySummary"), || json!({}))) {
        db.run(
            "INSERT OR REPLACE INTO usageDaily(dateKey, data) VALUES(?, ?)",
            &[Value::from(date_key), stringify_json(&day)],
        )?;
    }
    let lifetime = js::get(data, "totalRequestsLifetime");
    if lifetime.is_number() {
        set_meta_sync(db, "totalRequestsLifetime", lifetime)?;
    }
    Ok(())
}

/// migrate.js:198-203 `importLegacyDisabled`.
fn import_legacy_disabled(db: &Adapter, data: &Value) -> Result<()> {
    let disabled = js::get_undefined(data, "disabled");
    // `typeof data.disabled !== "object"`: an array is an object, and so is `null`.
    let is_object = !js::is_undefined(&disabled) && (disabled.is_object() || disabled.is_array());
    if !is_object && !disabled.is_null() {
        return Ok(());
    }
    if disabled.is_null() {
        // `Object.entries(null)`
        return Err(Error::named(
            "TypeError",
            "Cannot convert undefined or null to object",
            json!({}),
        ));
    }
    for (provider, ids) in js::entries(&disabled) {
        db.run(
            "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('disabledModels', ?, ?)",
            &[
                Value::from(provider),
                stringify_json(&value_or(&ids, || json!([]))),
            ],
        )?;
    }
    Ok(())
}

/// migrate.js:205-213 `importLegacyDetails`.
fn import_legacy_details(db: &Adapter, data: &Value, clock: &dyn Clock) -> Result<()> {
    let Some(records) = js::get(data, "records").as_array() else {
        return Ok(());
    };
    let now = || Value::String(js::iso_string(clock.new_date()));
    for r in records {
        db.run(
            "INSERT OR REPLACE INTO requestDetails(id, timestamp, provider, model, connectionId, status, data) VALUES(?, ?, ?, ?, ?, ?, ?)",
            &[
                read_prop(r, "id")?,
                value_or(&read_prop(r, "timestamp")?, now),
                value_or(&read_prop(r, "provider")?, || Value::Null),
                value_or(&read_prop(r, "model")?, || Value::Null),
                value_or(&read_prop(r, "connectionId")?, || Value::Null),
                value_or(&read_prop(r, "status")?, || Value::Null),
                stringify_json(r),
            ],
        )?;
    }
    Ok(())
}

/// migrate.js:216-297 `runMigrationOnce(adapter)`. Called once per process by the caller.
pub fn run_migration_once(
    db: &Adapter,
    paths: &MigratePaths,
    app_version: &str,
    clock: &dyn Clock,
    utc_offset_secs: i64,
) -> Result<()> {
    // Capture freshness BEFORE migrations stamp _meta.
    let fresh = is_fresh_db(db);

    prune_old_backups(&paths.backups_dir);

    db.exec(&build_create_table_sql(
        "_meta",
        crate::schema::meta_table_def(),
    ))?;

    let stored_schema_ver = version_number(&get_meta_sync(
        db,
        "backupSchemaVersion",
        &Value::String("0".into()),
    )?);
    let schema_changing = !fresh && stored_schema_ver < SCHEMA_VERSION;
    if schema_changing {
        // makeBackupDir(label) names the folder; backupDbLite returns the file inside it. The
        // original logs the folder (`backupDir`).
        let made = make_backup_dir(
            &paths.backups_dir,
            &format!("schema-{stored_schema_ver}-to-{SCHEMA_VERSION}"),
            clock.new_date(),
            utc_offset_secs,
        );
        match made.map_err(io_error).and_then(|dir| {
            backup_db_lite(db, &dir, "data.sqlite")?;
            Ok(dir)
        }) {
            Ok(backup_dir) => {
                prune_old_backups(&paths.backups_dir);
                tracing::info!(
                    "{}",
                    format!(
                        "[DB][migrate] pre-schema backup {stored_schema_ver} → {SCHEMA_VERSION}: {backup_dir}"
                    )
                );
            }
            Err(e) => {
                tracing::warn!(
                    "{}",
                    format!(
                        "[DB][migrate] pre-schema backup failed (continuing): {}",
                        e.message()
                    )
                );
            }
        }
    }

    // 1. Always run versioned migrations chain (skip-version safe)
    let _ = run_versioned_migrations(db)?;

    // 2. Additive sync (auto add missing columns/indexes declared in TABLES)
    sync_schema_from_tables(db)?;

    // Stamp the schema version we just reached so future boots skip re-backup.
    set_meta_sync(
        db,
        "backupSchemaVersion",
        &Value::Number(SCHEMA_VERSION.into()),
    )?;

    // 3. One-time legacy JSON import (only if DB was fresh on entry)
    let already_imported = Path::new(&paths.migrated_marker).exists();
    let legacy_main = read_json_safe(&paths.legacy[0]);
    let legacy_usage = read_json_safe(&paths.legacy[1]);
    let legacy_disabled = read_json_safe(&paths.legacy[2]);
    let legacy_details = read_json_safe(&paths.legacy[3]);
    let has_legacy = [
        &legacy_main,
        &legacy_usage,
        &legacy_disabled,
        &legacy_details,
    ]
    .iter()
    .any(|v| v.as_ref().is_some_and(js::truthy));

    if fresh && has_legacy && !already_imported {
        let t0 = clock.date_now();
        let backup_dir = make_backup_dir(
            &paths.backups_dir,
            "migrate-from-json",
            clock.new_date(),
            utc_offset_secs,
        )
        .map_err(io_error)?;
        for f in &paths.legacy {
            let _ = backup_file(f, &backup_dir, None);
        }
        let imported = db.transaction(|db| {
            import_legacy_main(db, legacy_main.as_ref().unwrap_or(&Value::Null), clock)?;
            import_legacy_usage(db, legacy_usage.as_ref().unwrap_or(&Value::Null), clock)?;
            import_legacy_disabled(db, legacy_disabled.as_ref().unwrap_or(&Value::Null))?;
            import_legacy_details(db, legacy_details.as_ref().unwrap_or(&Value::Null), clock)?;
            set_meta_sync(db, "appVersion", &Value::from(app_version))?;
            set_meta_sync(
                db,
                "backupSchemaVersion",
                &Value::Number(SCHEMA_VERSION.into()),
            )?;
            set_meta_sync(
                db,
                "migratedAt",
                &Value::String(js::iso_string(clock.new_date())),
            )?;
            Ok(())
        });
        match imported {
            Ok(()) => {}
            Err(e) if e.name() == Some("MigrationAborted") => {
                // `console.error(message)`: one argument.
                tracing::error!(
                    "{}",
                    format!(
                        "[DB][migrate] aborted: {} | legacy JSON kept | backup: {backup_dir}",
                        e.message()
                    )
                );
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        let _ = fs::write(&paths.migrated_marker, js::iso_string(clock.new_date()));
        prune_old_backups(&paths.backups_dir);
        tracing::info!(
            "{}",
            format!(
                "[DB][migrate] JSON → SQLite in {}ms | legacy JSON kept at DATA_DIR | backup: {backup_dir}",
                clock.date_now() - t0
            )
        );
        return Ok(());
    }

    let old_ver = get_meta_sync(db, "appVersion", &Value::Null)?;
    if old_ver != app_version {
        set_meta_sync(db, "appVersion", &Value::from(app_version))?;
    }
    Ok(())
}
