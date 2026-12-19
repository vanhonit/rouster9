//! Port of `exportDb` and `importDb` from `src/lib/db/index.js`.
use super::Ctx;
use super::{
    key_access::{
        key_access_from_columns, key_access_to_columns, key_access_unrestricted,
        validate_key_access_input,
    },
    settings_repo::export_settings,
};
use crate::{
    error::{Error, Result},
    helpers::{parse_json, stringify_json},
    js,
};
use serde_json::{Value, json};

fn rows(ctx: &Ctx<'_>, sql: &str) -> Result<Vec<Value>> {
    ctx.adapter.all(sql, &[])
}
fn data_row(row: &Value, keys: &[&str]) -> Value {
    let mut out = parse_json(row.get("data").unwrap_or(&Value::Null), &json!({}));
    for key in keys {
        js::set(&mut out, key, row.get(*key).cloned().unwrap_or(Value::Null));
    }
    out
}
fn active(row: &Value) -> Value {
    Value::Bool(row.get("isActive") == Some(&json!(1)))
}
// `r.<col> || null` on a raw `SELECT *` row (index.js:82).
fn or_null_column(row: &Value, key: &str) -> Value {
    let value = row.get(key).cloned().unwrap_or(Value::Null);
    if js::truthy(&value) {
        value
    } else {
        Value::Null
    }
}

// index.js:73-96
pub fn export_db(ctx: &Ctx<'_>) -> Result<Value> {
    let mut out = json!({
        "settings": export_settings(ctx)?,
        "providerConnections": [],
        "providerNodes": [],
        "proxyPools": [],
        "apiKeys": [],
        "combos": [],
        "modelAliases": {},
        "customModels": [],
        "mitmAlias": {},
        "pricing": {}
    });
    for row in rows(ctx, "SELECT * FROM providerConnections")? {
        let mut x = data_row(
            &row,
            &["id", "provider", "authType", "name", "email", "priority"],
        );
        js::set(&mut x, "isActive", active(&row));
        js::set(
            &mut x,
            "createdAt",
            row.get("createdAt").cloned().unwrap_or(Value::Null),
        );
        js::set(
            &mut x,
            "updatedAt",
            row.get("updatedAt").cloned().unwrap_or(Value::Null),
        );
        if let Some(array) = out["providerConnections"].as_array_mut() {
            array.push(x);
        }
    }
    for row in rows(ctx, "SELECT * FROM providerNodes")? {
        if let Some(array) = out["providerNodes"].as_array_mut() {
            array.push(data_row(
                &row,
                &["id", "type", "name", "createdAt", "updatedAt"],
            ));
        }
    }
    for row in rows(ctx, "SELECT * FROM proxyPools")? {
        let mut x = data_row(&row, &["id"]);
        js::set(&mut x, "isActive", active(&row));
        js::set(
            &mut x,
            "testStatus",
            row.get("testStatus").cloned().unwrap_or(Value::Null),
        );
        js::set(
            &mut x,
            "createdAt",
            row.get("createdAt").cloned().unwrap_or(Value::Null),
        );
        js::set(
            &mut x,
            "updatedAt",
            row.get("updatedAt").cloned().unwrap_or(Value::Null),
        );
        if let Some(array) = out["proxyPools"].as_array_mut() {
            array.push(x);
        }
    }
    for row in rows(ctx, "SELECT * FROM apiKeys")? {
        let note = or_null_column(&row, "note");
        let api_key = json!({
            "id": row.get("id"),
            "key": row.get("key"),
            "name": row.get("name"),
            "note": note,
            "machineId": row.get("machineId"),
            "isActive": active(&row),
            "createdAt": row.get("createdAt"),
            "access": key_access_from_columns(
                row.get("accessRestricted").unwrap_or(&Value::Null),
                row.get("accessAllow").unwrap_or(&Value::Null),
            )
        });
        if let Some(array) = out["apiKeys"].as_array_mut() {
            array.push(api_key);
        }
    }
    for row in rows(ctx, "SELECT * FROM combos")? {
        let models = json!([]);
        let combo = json!({
            "id": row.get("id"),
            "name": row.get("name"),
            "kind": row.get("kind"),
            "models": parse_json(row.get("models").unwrap_or(&Value::Null), &models),
            "createdAt": row.get("createdAt"),
            "updatedAt": row.get("updatedAt")
        });
        if let Some(array) = out["combos"].as_array_mut() {
            array.push(combo);
        }
    }
    for (scope, target) in [
        ("modelAliases", "modelAliases"),
        ("customModels", "customModels"),
        ("mitmAlias", "mitmAlias"),
        ("pricing", "pricing"),
    ] {
        for row in ctx.adapter.all(
            &format!("SELECT key, value FROM kv WHERE scope = '{scope}'"),
            &[],
        )? {
            let value = parse_json(row.get("value").unwrap_or(&Value::Null), &Value::Null);
            if target == "customModels" {
                if let Some(array) = out[target].as_array_mut() {
                    array.push(value);
                }
            } else if let Some(key) = row.get("key").and_then(Value::as_str) {
                out[target][key] = value;
            }
        }
    }
    Ok(out)
}

fn iso(ctx: &Ctx<'_>, value: &Value) -> Value {
    if js::truthy(value) {
        value.clone()
    } else {
        Value::String(js::iso_string(ctx.clock.new_date()))
    }
}
fn array(p: &Value, key: &str) -> Result<Vec<Value>> {
    let value = js::get(p, key);
    if !js::truthy(value) {
        return Ok(Vec::new());
    }
    js::for_of(&format!("payload.{key}"), value)
}

// index.js:98-177
pub fn import_db(ctx: &Ctx<'_>, payload: Option<&Value>) -> Result<Value> {
    let p = payload.ok_or_else(|| Error::plain("Invalid database payload"))?;
    if !p.is_object() || js::is_array(p) {
        return Err(Error::plain("Invalid database payload"));
    }
    ctx.adapter.transaction(|db| {
        for sql in [
            "DELETE FROM settings",
            "DELETE FROM providerConnections",
            "DELETE FROM providerNodes",
            "DELETE FROM proxyPools",
            "DELETE FROM apiKeys",
            "DELETE FROM combos",
            "DELETE FROM kv WHERE scope IN ('modelAliases', 'customModels', 'mitmAlias', 'pricing')",
        ] {
            db.run(sql, &[])?;
        }
        if js::truthy(js::get(p, "settings")) {
            db.run(
                "INSERT INTO settings(id, data) VALUES(1, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                &[stringify_json(js::get(p, "settings"))],
            )?;
        }
        for c in array(p, "providerConnections")? {
            let (id, provider, auth, name, email, priority, active_v, created, updated, rest) =
                split(&c)?;
            let auth = if js::truthy(&auth) { auth } else { Value::String("oauth".into()) };
            let name = if js::truthy(&name) { name } else { Value::Null };
            let email = if js::truthy(&email) { email } else { Value::Null };
            let priority = if js::truthy(&priority) { priority } else { Value::Null };
            let is_active = if active_v == Value::Bool(false) { json!(0) } else { json!(1) };
            db.run(
                "INSERT OR REPLACE INTO providerConnections(id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    id,
                    provider,
                    auth,
                    name,
                    email,
                    priority,
                    is_active,
                    stringify_json(&rest),
                    iso(ctx, &created),
                    iso(ctx, &updated),
                ],
            )?;
        }
        for n in array(p, "providerNodes")? {
            let (id, typ, name, created, updated, rest) = split5(&n)?;
            let typ = if js::truthy(&typ) { typ } else { Value::Null };
            let name = if js::truthy(&name) { name } else { Value::Null };
            db.run(
                "INSERT OR REPLACE INTO providerNodes(id, type, name, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[id, typ, name, stringify_json(&rest), iso(ctx, &created), iso(ctx, &updated)],
            )?;
        }
        for x in array(p, "proxyPools")? {
            let (id, active_v, status, created, updated, rest) = split_proxy(&x)?;
            let is_active = if active_v == Value::Bool(false) { json!(0) } else { json!(1) };
            let status = if js::truthy(&status) { status } else { Value::String("unknown".into()) };
            db.run(
                "INSERT OR REPLACE INTO proxyPools(id, isActive, testStatus, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[id, is_active, status, stringify_json(&rest), iso(ctx, &created), iso(ctx, &updated)],
            )?;
        }
        for k in array(p, "apiKeys")? {
            let access = if js::has_own(&k, "access") {
                validate_key_access_input(js::get(&k, "access"))
                    .map_err(|e| Error::plain(format!("apiKeys {}: {e}", js::to_string(js::get(&k, "id")))))?
            } else {
                key_access_unrestricted()
            };
            let (restricted, allow) = key_access_to_columns(&access);
            let name = if js::truthy(js::get(&k, "name")) { js::get(&k, "name").clone() } else { Value::Null };
            let note = if js::truthy(js::get(&k, "note")) { js::get(&k, "note").clone() } else { Value::Null };
            let machine_id = if js::truthy(js::get(&k, "machineId")) { js::get(&k, "machineId").clone() } else { Value::Null };
            let is_active = if js::get(&k, "isActive") == &Value::Bool(false) { json!(0) } else { json!(1) };
            db.run(
                "INSERT OR REPLACE INTO apiKeys(id, key, name, note, machineId, isActive, createdAt, accessRestricted, accessAllow) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    js::get_undefined(&k, "id"),
                    js::get_undefined(&k, "key"),
                    name,
                    note,
                    machine_id,
                    is_active,
                    iso(ctx, js::get(&k, "createdAt")),
                    restricted,
                    allow,
                ],
            )?;
        }
        for c in array(p, "combos")? {
            let empty_models = json!([]);
            let models = if js::truthy(js::get(&c, "models")) {
                js::get(&c, "models")
            } else {
                &empty_models
            };
            let kind = if js::truthy(js::get(&c, "kind")) {
                js::get(&c, "kind").clone()
            } else {
                Value::Null
            };
            db.run(
                "INSERT OR REPLACE INTO combos(id, name, kind, models, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
                &[
                    js::get_undefined(&c, "id"),
                    js::get_undefined(&c, "name"),
                    kind,
                    stringify_json(models),
                    iso(ctx, js::get(&c, "createdAt")),
                    iso(ctx, js::get(&c, "updatedAt")),
                ],
            )?;
        }
        for (k, v) in js::entries(js::get(p, "modelAliases")) {
            db.run(
                "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('modelAliases', ?, ?)",
                &[k.into(), stringify_json(&v)],
            )?;
        }
        for m in array(p, "customModels")? {
            let model_type = if js::truthy(js::get(&m, "type")) {
                js::to_string(js::get(&m, "type"))
            } else {
                "llm".into()
            };
            let key = format!(
                "{}|{}|{}",
                js::to_string(js::get(&m, "providerAlias")),
                js::to_string(js::get(&m, "id")),
                model_type,
            );
            db.run(
                "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('customModels', ?, ?)",
                &[key.into(), stringify_json(&m)],
            )?;
        }
        for (k, v) in js::entries(js::get(p, "mitmAlias")) {
            let empty = json!({});
            let value = if js::truthy(&v) { &v } else { &empty };
            db.run(
                "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('mitmAlias', ?, ?)",
                &[k.into(), stringify_json(value)],
            )?;
        }
        for (k, v) in js::entries(js::get(p, "pricing")) {
            let empty = json!({});
            let value = if js::truthy(&v) { &v } else { &empty };
            db.run(
                "INSERT OR REPLACE INTO kv(scope, key, value) VALUES('pricing', ?, ?)",
                &[k.into(), stringify_json(value)],
            )?;
        }
        Ok(())
    })?;
    export_db(ctx)
}
type ConnectionParts = (
    Value,
    Value,
    Value,
    Value,
    Value,
    Value,
    Value,
    Value,
    Value,
    Value,
);

fn split(v: &Value) -> Result<ConnectionParts> {
    let (a, r) = js::destructure(
        "c",
        v,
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
    Ok((
        a[0].clone(),
        a[1].clone(),
        a[2].clone(),
        a[3].clone(),
        a[4].clone(),
        a[5].clone(),
        a[6].clone(),
        a[7].clone(),
        a[8].clone(),
        r,
    ))
}
fn split5(v: &Value) -> Result<(Value, Value, Value, Value, Value, Value)> {
    let (a, r) = js::destructure("n", v, &["id", "type", "name", "createdAt", "updatedAt"])?;
    Ok((
        a[0].clone(),
        a[1].clone(),
        a[2].clone(),
        a[3].clone(),
        a[4].clone(),
        r,
    ))
}
fn split_proxy(v: &Value) -> Result<(Value, Value, Value, Value, Value, Value)> {
    let (a, r) = js::destructure(
        "p",
        v,
        &["id", "isActive", "testStatus", "createdAt", "updatedAt"],
    )?;
    Ok((
        a[0].clone(),
        a[1].clone(),
        a[2].clone(),
        a[3].clone(),
        a[4].clone(),
        r,
    ))
}
pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    Some(match name {
        "exportDb" => export_db(ctx),
        "importDb" => import_db(ctx, args.first().filter(|v| !js::is_undefined(v))),
        _ => return None,
    })
}
