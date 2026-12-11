//! `src/lib/db/helpers/jsonCol.js`, `nullBytes.js`, `metaStore.js`, `kvStore.js`.
//!
//! `parseJson` / `stringifyJson` keep the original's contract: a column holds JSON text.

use serde_json::Value;

use crate::adapter::Adapter;
use crate::error::Result;
use crate::js;

/// jsonCol.js:1-5 `parseJson(str, fallback = null)`.
pub fn parse_json(v: &Value, fallback: &Value) -> Value {
    if v.is_null() {
        return fallback.clone();
    }
    match v {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| fallback.clone()),
        other => other.clone(),
    }
}

/// jsonCol.js:7-9 `stringifyJson(value)`: `JSON.stringify(value ?? null)`.
pub fn stringify_json(v: &Value) -> Value {
    Value::String(match v {
        Value::Null => "null".into(),
        other if js::is_undefined(other) => "null".into(),
        other => js::stringify(other),
    })
}

/// nullBytes.js:27-30 `stripNullBytes`.
pub fn strip_null_bytes(v: &Value) -> Value {
    match v {
        Value::String(s) if s.contains('\0') => Value::String(s.replace('\0', "")),
        other => other.clone(),
    }
}

/// metaStore.js:15-21 `getMetaSync(adapter, key, fallback = null)`.
pub fn get_meta_sync(db: &Adapter, key: &str, fallback: &Value) -> Result<Value> {
    match db.get("SELECT value FROM _meta WHERE key = ?", &[Value::from(key)])? {
        Some(row) => Ok(row.get("value").cloned().unwrap_or(Value::Null)),
        None => Ok(fallback.clone()),
    }
}

/// metaStore.js:23-25 `setMetaSync(adapter, key, value)`: `String(value)`.
pub fn set_meta_sync(db: &Adapter, key: &str, value: &Value) -> Result<()> {
    db.run(
        "INSERT INTO _meta(key, value) VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        &[Value::from(key), Value::String(js::to_string(value))],
    )?;
    Ok(())
}

/// metaStore.js:1-12 `getMeta` / `setMeta`.
pub fn get_meta(db: &Adapter, key: &str, fallback: &Value) -> Result<Value> {
    get_meta_sync(db, key, fallback)
}

pub fn set_meta(db: &Adapter, key: &str, value: &Value) -> Result<()> {
    set_meta_sync(db, key, value)
}

/// kvStore.js:4-9 `makeKv(scope).get(key, fallback)`.
pub fn kv_get(db: &Adapter, scope: &str, key: &str, fallback: &Value) -> Result<Value> {
    match db.get(
        "SELECT value FROM kv WHERE scope = ? AND key = ?",
        &[Value::from(scope), Value::from(key)],
    )? {
        Some(row) => Ok(parse_json(
            row.get("value").unwrap_or(&Value::Null),
            fallback,
        )),
        None => Ok(fallback.clone()),
    }
}

/// kvStore.js:10-17 `getAll()`: an object keyed by `key`, in row order.
pub fn kv_get_all(db: &Adapter, scope: &str) -> Result<Value> {
    let rows = db.all(
        "SELECT key, value FROM kv WHERE scope = ?",
        &[Value::from(scope)],
    )?;
    let mut out = serde_json::Map::new();
    for r in rows {
        let key = js::to_string(r.get("key").unwrap_or(&Value::Null));
        out.insert(
            key,
            parse_json(r.get("value").unwrap_or(&Value::Null), &Value::Null),
        );
    }
    Ok(Value::Object(out))
}

/// kvStore.js:18-20 `set(key, value)`.
pub fn kv_set(db: &Adapter, scope: &str, key: &str, value: &Value) -> Result<()> {
    db.run(
        "INSERT INTO kv(scope, key, value) VALUES(?, ?, ?) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value",
        &[Value::from(scope), Value::from(key), stringify_json(value)],
    )?;
    Ok(())
}

/// kvStore.js:21-29 `setMany(obj)`: inside one transaction, in key order.
pub fn kv_set_many(db: &Adapter, scope: &str, obj: &Value) -> Result<()> {
    db.transaction(|db| {
        for (k, v) in js::entries(obj) {
            kv_set(db, scope, &k, &v)?;
        }
        Ok(())
    })
}

/// kvStore.js:30-32 `remove(key)`.
pub fn kv_remove(db: &Adapter, scope: &str, key: &str) -> Result<()> {
    db.run(
        "DELETE FROM kv WHERE scope = ? AND key = ?",
        &[Value::from(scope), Value::from(key)],
    )?;
    Ok(())
}

/// kvStore.js:33-35 `clear()`.
pub fn kv_clear(db: &Adapter, scope: &str) -> Result<()> {
    db.run("DELETE FROM kv WHERE scope = ?", &[Value::from(scope)])?;
    Ok(())
}
