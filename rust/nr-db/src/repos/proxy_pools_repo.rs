//! Port of `src/lib/db/repos/proxyPoolsRepo.js`.

use serde_json::{Value, json};

use super::Ctx;
use crate::adapter::Adapter;
use crate::error::Result;
use crate::helpers::{parse_json, stringify_json};
use crate::js;

fn row_to_pool(row: Option<&Value>) -> Value {
    let Some(row) = row else { return Value::Null };
    let mut extra = parse_json(js::get(row, "data"), &json!({}));
    if !extra.is_object() {
        extra = json!({});
    }
    js::set(&mut extra, "id", js::get(row, "id").clone());
    js::set(
        &mut extra,
        "isActive",
        json!(js::get(row, "isActive") == &json!(1) || js::get(row, "isActive") == &json!(true)),
    );
    js::set(&mut extra, "testStatus", js::get(row, "testStatus").clone());
    js::set(&mut extra, "createdAt", js::get(row, "createdAt").clone());
    js::set(&mut extra, "updatedAt", js::get(row, "updatedAt").clone());
    extra
}

fn pool_to_row(pool: &Value) -> Result<Value> {
    let (named, rest) = js::destructure(
        "p",
        pool,
        &["id", "isActive", "testStatus", "createdAt", "updatedAt"],
    )?;
    let id = &named[0];
    let is_active = &named[1];
    let test_status = &named[2];
    let created_at = &named[3];
    let updated_at = &named[4];
    Ok(json!({
        "id": id,
        "isActive": if is_active == &json!(false) { 0 } else { 1 },
        "testStatus": if test_status.is_null() { Value::Null } else { test_status.clone() },
        "data": stringify_json(&rest),
        "createdAt": created_at,
        "updatedAt": updated_at,
    }))
}

fn upsert(db: &Adapter, pool: &Value) -> Result<()> {
    let row = pool_to_row(pool)?;
    db.run(
        "INSERT INTO proxyPools(id, isActive, testStatus, data, createdAt, updatedAt)\n     VALUES(?, ?, ?, ?, ?, ?)\n     ON CONFLICT(id) DO UPDATE SET\n       isActive=excluded.isActive, testStatus=excluded.testStatus,\n       data=excluded.data, updatedAt=excluded.updatedAt",
        &[
            js::get(&row, "id").clone(),
            js::get(&row, "isActive").clone(),
            js::get(&row, "testStatus").clone(),
            js::get(&row, "data").clone(),
            js::get(&row, "createdAt").clone(),
            js::get(&row, "updatedAt").clone(),
        ],
    )?;
    Ok(())
}

fn arg(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or_else(js::undefined)
}

fn value_or(value: Option<&Value>, fallback: Value) -> Value {
    value.filter(|v| js::truthy(v)).cloned().unwrap_or(fallback)
}

// proxyPoolsRepo.js:42-51
pub fn get_proxy_pools(ctx: &Ctx<'_>, filter: Option<&Value>) -> Result<Value> {
    if filter.is_some_and(Value::is_null) {
        return Err(crate::error::Error::named(
            "TypeError",
            "Cannot read properties of null (reading 'isActive')",
            json!({}),
        ));
    }
    let filter = filter.cloned().unwrap_or_else(|| json!({}));
    let mut where_parts = Vec::new();
    let mut params = Vec::new();
    let active = js::get_undefined(&filter, "isActive");
    if !js::is_undefined(&active) {
        where_parts.push("isActive = ?");
        params.push(json!(if js::truthy(&active) { 1 } else { 0 }));
    }
    let status = js::get(&filter, "testStatus");
    if js::truthy(status) {
        where_parts.push("testStatus = ?");
        params.push(status.clone());
    }
    let sql = format!(
        "SELECT * FROM proxyPools{}",
        if where_parts.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", where_parts.join(" AND "))
        }
    );
    let mut pools: Vec<Value> = ctx
        .adapter
        .all(&sql, &params)?
        .iter()
        .map(|row| row_to_pool(Some(row)))
        .collect();
    pools.sort_by(|a, b| {
        let left = js::get(b, "updatedAt")
            .as_str()
            .and_then(js::parse_iso_ms)
            .unwrap_or(0);
        let right = js::get(a, "updatedAt")
            .as_str()
            .and_then(js::parse_iso_ms)
            .unwrap_or(0);
        left.cmp(&right)
    });
    Ok(Value::Array(pools))
}

// proxyPoolsRepo.js:54-57
pub fn get_proxy_pool_by_id(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    Ok(row_to_pool(
        ctx.adapter
            .get("SELECT * FROM proxyPools WHERE id = ?", &[arg(id)])?
            .as_ref(),
    ))
}

// proxyPoolsRepo.js:59-78
pub fn create_proxy_pool(ctx: &Ctx<'_>, data: Option<&Value>) -> Result<Value> {
    let data = data.unwrap_or(&Value::Null);
    // Line 61 reads the clock before line 63 reads `data.id`: a call whose data is `null` or
    // `undefined` still advances the clock before it throws.
    let now = Value::String(js::iso_string(ctx.clock.new_date()));
    if data.is_null() || js::is_undefined(data) {
        let what = if data.is_null() { "null" } else { "undefined" };
        return Err(crate::error::Error::named(
            "TypeError",
            format!("Cannot read properties of {what} (reading 'id')"),
            json!({}),
        ));
    }
    // `data.id || uuidv4()`: the id is generated only when the data has none.
    let id = if js::truthy(js::get(data, "id")) {
        js::get(data, "id").clone()
    } else {
        Value::String(ctx.deps.uuid.uuid_v4())
    };
    let pool = json!({
        "id": id,
        "name": js::get_undefined(data, "name"),
        "proxyUrl": js::get_undefined(data, "proxyUrl"),
        "noProxy": value_or(Some(js::get(data, "noProxy")), Value::String(String::new())),
        "type": value_or(Some(js::get(data, "type")), Value::String("http".into())),
        "isActive": if !js::is_undefined(&js::get_undefined(data, "isActive")) { js::get(data, "isActive").clone() } else { Value::Bool(true) },
        "strictProxy": js::get(data, "strictProxy") == &Value::Bool(true),
        "testStatus": value_or(Some(js::get(data, "testStatus")), Value::String("unknown".into())),
        "lastTestedAt": value_or(Some(js::get(data, "lastTestedAt")), Value::Null),
        "lastError": value_or(Some(js::get(data, "lastError")), Value::Null),
        "createdAt": now,
        "updatedAt": now,
    });
    upsert(&ctx.adapter, &pool)?;
    Ok(pool)
}

// proxyPoolsRepo.js:80-91
pub fn update_proxy_pool(ctx: &Ctx<'_>, id: Option<&Value>, data: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    let mut result = Value::Null;
    ctx.adapter.transaction(|db| {
        let Some(row) = db.get(
            "SELECT * FROM proxyPools WHERE id = ?",
            std::slice::from_ref(&id),
        )?
        else {
            return Ok(());
        };
        let mut merged = js::spread(&row_to_pool(Some(&row)), data.unwrap_or(&Value::Null));
        js::set(
            &mut merged,
            "updatedAt",
            Value::String(js::iso_string(ctx.clock.new_date())),
        );
        upsert(db, &merged)?;
        result = merged;
        Ok(())
    })?;
    Ok(result)
}

// proxyPoolsRepo.js:93-103
pub fn delete_proxy_pool(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    let mut removed = Value::Null;
    ctx.adapter.transaction(|db| {
        let Some(row) = db.get(
            "SELECT * FROM proxyPools WHERE id = ?",
            std::slice::from_ref(&id),
        )?
        else {
            return Ok(());
        };
        removed = row_to_pool(Some(&row));
        db.run(
            "DELETE FROM proxyPools WHERE id = ?",
            std::slice::from_ref(&id),
        )?;
        Ok(())
    })?;
    Ok(removed)
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let missing = js::undefined();
    let arg = |i: usize| {
        args.get(i)
            .filter(|value| !js::is_undefined(value))
            .or(Some(&missing))
    };
    Some(match name {
        "getProxyPools" => get_proxy_pools(ctx, arg(0)),
        "getProxyPoolById" => get_proxy_pool_by_id(ctx, arg(0)),
        "createProxyPool" => create_proxy_pool(ctx, arg(0)),
        "updateProxyPool" => update_proxy_pool(ctx, arg(0), arg(1)),
        "deleteProxyPool" => delete_proxy_pool(ctx, arg(0)),
        _ => return None,
    })
}
