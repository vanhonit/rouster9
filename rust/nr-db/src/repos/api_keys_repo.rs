//! Port of `src/lib/db/repos/apiKeysRepo.js`.
use super::Ctx;
use super::key_access::{key_access_from_columns, key_access_to_columns, key_access_unrestricted};
use crate::error::Result;
use crate::js;
use serde_json::{Value, json};

// apiKeysRepo.js:7-10 `limitFromColumns`: null unless the row carries a usable limit. The
// negated compare keeps NaN out of the limit: JS `!(v > 0)` is `v <= 0 || NaN`, not `v <= 0`.
fn limit_from_columns(row: &Value) -> Value {
    let limit_type = js::get(row, "limitType");
    let limit_value = js::get(row, "limitValue");
    let value = js::to_number(limit_value);
    if !js::truthy(limit_type) || value <= 0.0 || value.is_nan() {
        return Value::Null;
    }
    let reset = js::get(row, "limitReset");
    json!({
        "type": limit_type,
        "value": limit_value,
        "reset": if js::truthy(reset) { reset.clone() } else { json!("never") },
    })
}

// apiKeysRepo.js:12-14 `limitToColumns`: a truthy limit binds type/value/reset as JS reads them
// (`limit.x` of a non-object is `undefined`), anything else three NULLs.
fn limit_to_columns(limit: &Value) -> [Value; 3] {
    if js::truthy(limit) {
        [
            js::get_undefined(limit, "type"),
            js::get_undefined(limit, "value"),
            js::get_undefined(limit, "reset"),
        ]
    } else {
        [Value::Null, Value::Null, Value::Null]
    }
}

// `x || null` on a column / property read.
fn or_null(value: &Value) -> Value {
    if js::truthy(value) {
        value.clone()
    } else {
        Value::Null
    }
}

fn arg(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or_else(js::undefined)
}

// apiKeysRepo.js:16-30 `rowToKey`
fn row_to_key(row: Option<&Value>) -> Value {
    let Some(r) = row else {
        return Value::Null;
    };
    json!({
        "id": js::get(r, "id"),
        "key": js::get(r, "key"),
        "name": js::get(r, "name"),
        "note": or_null(js::get(r, "note")),
        "machineId": js::get(r, "machineId"),
        "isActive": js::get(r, "isActive") == &json!(1)
            || js::get(r, "isActive") == &json!(true),
        "createdAt": js::get(r, "createdAt"),
        "access": key_access_from_columns(
            js::get(r, "accessRestricted"),
            js::get(r, "accessAllow"),
        ),
        "limit": limit_from_columns(r),
        "expiresAt": or_null(js::get(r, "expiresAt")),
    })
}

// `new Date(v).getTime()` for a single argument: a number is the ms value itself, a string is
// parsed (ISO-8601; the DB layer only ever stores `toISOString()` strings — the ADR-038
// boundary), a boolean is 0/1, null is 0; anything else, and an unparseable string, is NaN.
fn date_time_ms(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => js::parse_iso_ms(s).map(|ms| ms as f64).unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        _ => f64::NAN,
    }
}

// keyLimits.js:21-23 `isKeyExpired`: `!!key?.expiresAt && new Date(key.expiresAt) <= now`.
pub fn is_key_expired(key: &Value, now_ms: f64) -> bool {
    let expires_at = js::get(key, "expiresAt");
    js::truthy(expires_at) && date_time_ms(expires_at) <= now_ms
}

// keyLimits.js:9-19 `limitPeriodBounds`' start: the instant the reset period containing `now`
// begins (calendar periods follow server local time; weeks start Monday). `None` for "never".
pub(super) fn limit_period_start_ms(reset: &Value, now_ms: i64) -> Option<i64> {
    let (year, month, day, ..) = js::local_parts(now_ms);
    let days = js::days_from_civil(year, month + 1, day);
    if reset == &json!("daily") {
        Some(js::local_ms_of_days(days))
    } else if reset == &json!("weekly") {
        let monday = days - i64::from((js::local_weekday(now_ms) + 6) % 7);
        Some(js::local_ms_of_days(monday))
    } else if reset == &json!("monthly") {
        Some(js::local_ms(year, month, 1, 0, 0, 0))
    } else {
        None
    }
}

// apiKeysRepo.js:32-36
pub fn get_api_keys(ctx: &Ctx<'_>) -> Result<Value> {
    Ok(Value::Array(
        ctx.adapter
            .all("SELECT * FROM apiKeys ORDER BY createdAt ASC", &[])?
            .iter()
            .map(|r| row_to_key(Some(r)))
            .collect(),
    ))
}

// apiKeysRepo.js:38-42
pub fn get_api_key_by_id(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    Ok(row_to_key(
        ctx.adapter
            .get("SELECT * FROM apiKeys WHERE id = ?", &[id])?
            .as_ref(),
    ))
}

// apiKeysRepo.js:44-50 (used by the /v1 handlers to read the presented key's access settings)
pub fn get_api_key_by_key(ctx: &Ctx<'_>, key: Option<&Value>) -> Result<Value> {
    let key = arg(key);
    if !js::truthy(&key) {
        return Ok(Value::Null);
    }
    Ok(row_to_key(
        ctx.adapter
            .get("SELECT * FROM apiKeys WHERE key = ?", &[key])?
            .as_ref(),
    ))
}

// apiKeysRepo.js:52-76
pub fn create_api_key(
    ctx: &Ctx<'_>,
    name: Option<&Value>,
    machine_id: Option<&Value>,
    limits: Option<&Value>,
) -> Result<Value> {
    let name = arg(name);
    let machine = arg(machine_id);
    let limits = arg(limits);
    if !js::truthy(&machine) {
        return Err(crate::error::Error::plain("machineId is required"));
    }
    let generated = ctx
        .deps
        .api_key
        .generate_api_key_with_machine(&js::to_string(&machine))?;
    let now = Value::String(js::iso_string(ctx.clock.new_date()));
    let id = Value::String(ctx.deps.uuid.uuid_v4());
    let key = js::get(&generated, "key").clone();
    // apiKeysRepo.js:66-67 `limits.limit || null`: the parameter defaults to `{}`, so only a
    // null `limits` throws as the literal reads it (after id and createdAt above).
    if limits.is_null() {
        return Err(crate::error::Error::named(
            "TypeError",
            "Cannot read properties of null (reading 'limit')",
            Value::Object(serde_json::Map::new()),
        ));
    }
    let limit = or_null(js::get(&limits, "limit"));
    let expires_at = or_null(js::get(&limits, "expiresAt"));
    let access = key_access_unrestricted();
    let (restricted, allow) = key_access_to_columns(&access);
    let out = json!({
        "id": id,
        "name": name,
        "note": Value::Null,
        "key": key,
        "machineId": machine,
        "isActive": true,
        "createdAt": now,
        "access": access,
        "limit": limit,
        "expiresAt": expires_at,
    });
    let [limit_type, limit_value, limit_reset] = limit_to_columns(js::get(&out, "limit"));
    ctx.adapter.run(
        "INSERT INTO apiKeys(id, key, name, machineId, isActive, createdAt, accessRestricted, accessAllow, note, limitType, limitValue, limitReset, expiresAt) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            js::get(&out, "id").clone(),
            js::get(&out, "key").clone(),
            js::get(&out, "name").clone(),
            js::get(&out, "machineId").clone(),
            json!(1),
            js::get(&out, "createdAt").clone(),
            restricted,
            allow,
            js::get(&out, "note").clone(),
            limit_type,
            limit_value,
            limit_reset,
            js::get(&out, "expiresAt").clone(),
        ],
    )?;
    Ok(out)
}

// apiKeysRepo.js:78-94
pub fn update_api_key(ctx: &Ctx<'_>, id: Option<&Value>, data: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    let mut result = Value::Null;
    ctx.adapter.transaction(|db| {
        let Some(row) = db.get(
            "SELECT * FROM apiKeys WHERE id = ?",
            std::slice::from_ref(&id),
        )?
        else {
            return Ok(());
        };
        let merged = js::spread(&row_to_key(Some(&row)), data.unwrap_or(&Value::Null));
        let (restricted, allow) = key_access_to_columns(js::get(&merged, "access"));
        let active = if js::truthy(js::get(&merged, "isActive")) {
            1
        } else {
            0
        };
        let note = or_null(js::get(&merged, "note"));
        let [limit_type, limit_value, limit_reset] =
            limit_to_columns(js::get(&merged, "limit"));
        let expires_at = or_null(js::get(&merged, "expiresAt"));
        db.run(
            "UPDATE apiKeys SET key = ?, name = ?, machineId = ?, isActive = ?, accessRestricted = ?, accessAllow = ?, note = ?, limitType = ?, limitValue = ?, limitReset = ?, expiresAt = ? WHERE id = ?",
            &[
                js::get(&merged, "key").clone(),
                js::get(&merged, "name").clone(),
                js::get(&merged, "machineId").clone(),
                json!(active),
                restricted,
                allow,
                note,
                limit_type,
                limit_value,
                limit_reset,
                expires_at,
                id.clone(),
            ],
        )?;
        result = row_to_key(
            db.get(
                "SELECT * FROM apiKeys WHERE id = ?",
                std::slice::from_ref(&id),
            )?
            .as_ref(),
        );
        Ok(())
    })?;
    Ok(result)
}

// apiKeysRepo.js:96-100
pub fn delete_api_key(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    Ok(json!(
        ctx.adapter
            .run("DELETE FROM apiKeys WHERE id = ?", &[id])?
            .changes
            > 0
    ))
}

// apiKeysRepo.js:102-107
pub fn validate_api_key(ctx: &Ctx<'_>, key: Option<&Value>) -> Result<Value> {
    let key = arg(key);
    let row = ctx.adapter.get(
        "SELECT isActive, expiresAt FROM apiKeys WHERE key = ?",
        &[key],
    )?;
    // `isKeyExpired(row)` reads its default `now = new Date()` only when a row was found.
    let valid = row.as_ref().is_some_and(|row| {
        let now_ms = ctx.clock.new_date() as f64;
        !is_key_expired(row, now_ms)
            && (js::get(row, "isActive") == &json!(1) || js::get(row, "isActive") == &json!(true))
    });
    Ok(json!(valid))
}

// apiKeysRepo.js:109-119 `getApiKeyPeriodUsage`: spend of `key` in its limit's current reset
// period.
pub fn get_api_key_period_usage(
    ctx: &Ctx<'_>,
    key: Option<&Value>,
    reset: Option<&Value>,
    now: Option<&Value>,
) -> Result<Value> {
    let key = arg(key);
    let reset = arg(reset);
    let now = arg(now);
    let now_ms = if js::is_undefined(&now) {
        ctx.clock.new_date()
    } else {
        let ms = date_time_ms(&now);
        // An invalid `now` builds an invalid period date; JS throws at `start.toISOString()`
        // while evaluating the query's arguments, before the adapter runs.
        if ms.is_nan() {
            return Err(crate::error::Error::named(
                "RangeError",
                "Invalid time value",
                Value::Object(serde_json::Map::new()),
            ));
        }
        ms as i64
    };
    let start = limit_period_start_ms(&reset, now_ms).map(|ms| Value::String(js::iso_string(ms)));
    let sql = format!(
        "SELECT COALESCE(SUM(cost), 0) AS cost, COALESCE(SUM(promptTokens + completionTokens), 0) AS tokens\n     FROM usageHistory WHERE apiKey = {}",
        if start.is_some() {
            "? AND timestamp >= ?"
        } else {
            "?"
        }
    );
    let row = match &start {
        Some(start) => ctx.adapter.get(&sql, &[key, start.clone()])?,
        None => ctx.adapter.get(&sql, &[key])?,
    };
    // apiKeysRepo.js:118 `row?.cost || 0`
    let figure = |row: &Option<Value>, field: &str| -> Value {
        match row {
            Some(r) => {
                let v = js::get(r, field);
                if js::truthy(v) { v.clone() } else { json!(0) }
            }
            None => json!(0),
        }
    };
    Ok(json!({
        "cost": figure(&row, "cost"),
        "tokens": figure(&row, "tokens"),
    }))
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let missing = js::undefined();
    let arg = |i: usize| {
        args.get(i)
            .filter(|value| !js::is_undefined(value))
            .or(Some(&missing))
    };
    Some(match name {
        "getApiKeys" => get_api_keys(ctx),
        "getApiKeyById" => get_api_key_by_id(ctx, arg(0)),
        "getApiKeyByKey" => get_api_key_by_key(ctx, arg(0)),
        "createApiKey" => create_api_key(ctx, arg(0), arg(1), arg(2)),
        "updateApiKey" => update_api_key(ctx, arg(0), arg(1)),
        "deleteApiKey" => delete_api_key(ctx, arg(0)),
        "validateApiKey" => validate_api_key(ctx, arg(0)),
        "getApiKeyPeriodUsage" => get_api_key_period_usage(ctx, arg(0), arg(1), arg(2)),
        _ => return None,
    })
}
