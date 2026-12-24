//! Port of src/lib/db/repos/usageRepo.js, part 2: the readers `getUsageHistory`,
//! `getRecentLogs`, `getUsageStats` and `getChartData` with `loadDaysInRange`, and the
//! `maskApiKey` / `formatLogDate` helpers. The module state they read lives in `usage_repo.rs`.

use chrono::TimeZone;
use serde_json::{Map, Value, json};

use super::Ctx;
use super::usage_repo::{
    active_requests_of, add_field, console_error_text, entry_or_insert, first_truthy, js_add,
    last_error_provider, local_date_key_of, nullish, or_else, property, utf16_slice,
};
use crate::error::{Error, Result};
use crate::{helpers, js};

// usageRepo.js:17
const DAY_MS: f64 = 86_400_000.0;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn type_error(message: &str) -> Error {
    Error::named("TypeError", message, json!({}))
}

/// `PERIOD_MS[period]` (usageRepo.js:17): the key is the value as JS writes it.
fn period_ms(period: &Value) -> Value {
    match js::to_string(period).as_str() {
        "24h" => json!(86_400_000),
        "7d" => json!(604_800_000),
        "30d" => json!(2_592_000_000u64),
        "60d" => json!(5_184_000_000u64),
        _ => Value::Null,
    }
}

/// `Math.round(x)`: half way rounds towards positive infinity.
fn math_round(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    (x + 0.5).floor()
}

/// `Math.floor(x)`.
fn math_floor(x: f64) -> f64 {
    x.floor()
}

/// `new Date(value).getTime()`: a number as it is, an ISO string parsed; `NaN` when invalid.
fn date_instant(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(text) => {
            if let Some(ms) = js::parse_iso_ms(text) {
                return ms as f64;
            }
            // `YYYY-MM-DD` is UTC midnight; `YYYY-MM-DDTHH:MM:SS` without a zone is local time.
            if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
                return date
                    .and_hms_opt(0, 0, 0)
                    .map(|dt| dt.and_utc().timestamp_millis() as f64)
                    .unwrap_or(f64::NAN);
            }
            if let Ok(local) = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S") {
                return chrono::Local
                    .from_local_datetime(&local)
                    .earliest()
                    .map(|instant| instant.timestamp_millis() as f64)
                    .unwrap_or(f64::NAN);
            }
            f64::NAN
        }
        _ => f64::NAN,
    }
}

/// `new Date(value).toISOString()` of a filter value (it throws on an invalid date).
fn date_to_iso(value: &Value) -> Result<String> {
    let ms = date_instant(value);
    if ms.is_finite() && ms.abs() <= 8.64e15 {
        Ok(js::iso_string(ms as i64))
    } else {
        Err(Error::named("RangeError", "Invalid time value", json!({})))
    }
}

/// `a.getFullYear()}-${MM}-${DD}` of a local instant.
fn date_key_of(ms: i64) -> String {
    local_date_key_of(ms)
}

/// `d.toLocaleDateString("en-US", { month: "short", day: "numeric" })`: `Dec 10`.
fn date_label(ms: i64) -> String {
    let (_, month_index, day, ..) = js::local_parts(ms);
    format!("{} {day}", MONTHS[(month_index as usize).min(11)])
}

/// `d.toLocaleTimeString("en-US", { hour: "2-digit", minute: "2-digit", hour12: false })`: `15:03`.
fn time_label(ms: i64) -> String {
    let (_, _, _, hour, minute, _) = js::local_parts(ms);
    format!("{hour:02}:{minute:02}")
}

/// `d.setHours(0, 0, 0, 0)`: the local midnight of the day of an instant.
fn start_of_local_day(ms: i64) -> i64 {
    let (year, month_index, day, ..) = js::local_parts(ms);
    js::local_ms(year, month_index, day, 0, 0, 0)
}

/// usageRepo.js:6-12 `maskApiKey(key)`.
fn mask_api_key(key: &Value) -> Value {
    if !js::truthy(key) || !key.is_string() {
        return Value::Null;
    }
    let trimmed = js::trim(key.as_str().unwrap_or("")).to_string();
    if trimmed.encode_utf16().count() <= 12 {
        let first = String::from_utf16_lossy(&trimmed.encode_utf16().take(1).collect::<Vec<u16>>());
        return Value::String(format!("{first}***"));
    }
    Value::String(format!(
        "{}***{}",
        utf16_slice(&trimmed, 0, 8),
        utf16_slice(&trimmed, trimmed.encode_utf16().count() - 4, usize::MAX)
    ))
}

/// usageRepo.js:777-780 `formatLogDate(date)`: local time, `DD-MM-YYYY HH:MM:SS`.
fn format_log_date(ms: f64) -> String {
    if !ms.is_finite() {
        return "NaN-NaN-NaN NaN:NaN:NaN".to_string();
    }
    let (year, month_index, day, hour, minute, second) = js::local_parts(ms.trunc() as i64);
    format!(
        "{day:02}-{:02}-{year} {hour:02}:{minute:02}:{second:02}",
        month_index + 1
    )
}

/// usageRepo.js:318-336
pub fn get_usage_history(ctx: &Ctx<'_>, filter: Option<&Value>) -> Result<Value> {
    let empty = json!({});
    let filter = filter.unwrap_or(&empty);
    let mut conds: Vec<&str> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    for (key, cond) in [("provider", "provider = ?"), ("model", "model = ?")] {
        let value = property(filter, key)?;
        if js::truthy(value) {
            conds.push(cond);
            params.push(value.clone());
        }
    }
    let start = property(filter, "startDate")?;
    if js::truthy(start) {
        conds.push("timestamp >= ?");
        params.push(Value::String(date_to_iso(start)?));
    }
    let end = property(filter, "endDate")?;
    if js::truthy(end) {
        conds.push("timestamp <= ?");
        params.push(Value::String(date_to_iso(end)?));
    }
    let where_clause = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let rows = ctx.adapter.all(
        &format!(
            "SELECT timestamp, provider, model, connectionId, apiKey, endpoint, cost, status, tokens FROM usageHistory {where_clause} ORDER BY id ASC"
        ),
        &params,
    )?;
    let null = Value::Null;
    Ok(Value::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "timestamp": r.get("timestamp"),
                    "provider": r.get("provider"),
                    "model": r.get("model"),
                    "connectionId": r.get("connectionId"),
                    "apiKeyMasked": mask_api_key(r.get("apiKey").unwrap_or(&null)),
                    "endpoint": r.get("endpoint"),
                    "cost": r.get("cost"),
                    "status": r.get("status"),
                    "tokens": helpers::parse_json(r.get("tokens").unwrap_or(&null), &json!({})),
                })
            })
            .collect(),
    ))
}

/// usageRepo.js:785-815: everything inside a `try`; an error is logged with its message only
/// and `[]` is returned.
pub fn get_recent_logs(ctx: &Ctx<'_>, limit: Option<&Value>) -> Result<Value> {
    let limit = limit.cloned().unwrap_or(json!(200));
    match recent_logs(ctx, &limit) {
        Ok(logs) => Ok(logs),
        Err(e) => {
            console_error_text("[usageRepo] getRecentLogs failed:", e.message());
            Ok(json!([]))
        }
    }
}

fn recent_logs(ctx: &Ctx<'_>, limit: &Value) -> Result<Value> {
    let rows = ctx.adapter.all(
        "SELECT timestamp, provider, model, connectionId, promptTokens, completionTokens, status, tokens FROM usageHistory ORDER BY id DESC LIMIT ?",
        std::slice::from_ref(limit),
    )?;
    if rows.is_empty() {
        return Ok(json!([]));
    }
    // usageRepo.js:794-799: the connection names, inside their own `try`.
    let mut conn_map = Map::new();
    let names = super::connections_repo::get_provider_connections(ctx, None)
        .and_then(|connections| js::for_of_value(&connections))
        .and_then(|items| {
            let mut map = Map::new();
            let outcome = items
                .iter()
                .try_for_each(|c| -> std::result::Result<(), Error> {
                    let id = js::get(c, "id").clone();
                    let name = or_else(js::get(c, "name"), or_else(js::get(c, "email"), json!("")));
                    map.insert(js::to_string(&id), name);
                    Ok(())
                });
            outcome.map(|()| map)
        });
    if let Ok(map) = names {
        conn_map = map;
    }
    let mut logs = Vec::new();
    for r in &rows {
        let ts = format_log_date(date_instant(js::get(r, "timestamp")));
        // usageRepo.js:803: `r.provider?.toUpperCase() || "-"`.
        let upper = match js::get(r, "provider") {
            value if value.is_null() || js::is_undefined(value) => Value::Null,
            value => match value.as_str() {
                Some(text) => Value::String(text.to_uppercase()),
                None => return Err(type_error("r.provider.toUpperCase is not a function")),
            },
        };
        let p = or_else(&upper, json!("-"));
        let m = or_else(js::get(r, "model"), json!("-"));
        let connection_id = js::get(r, "connectionId");
        let account = match conn_map.get(&js::to_string(connection_id)) {
            Some(name) if js::truthy(name) => name.clone(),
            _ => {
                if js::truthy(connection_id) {
                    match connection_id.as_str() {
                        Some(text) => Value::String(utf16_slice(text, 0, 8)),
                        None => {
                            return Err(type_error("r.connectionId.slice is not a function"));
                        }
                    }
                } else {
                    json!("-")
                }
            }
        };
        let tokens = js::get(r, "tokens");
        let tk = if js::truthy(tokens) {
            helpers::parse_json(tokens, &json!({}))
        } else {
            json!({})
        };
        let sent = nullish(
            js::get(r, "promptTokens"),
            nullish(js::get(&tk, "prompt_tokens"), json!("-")),
        );
        let received = nullish(
            js::get(r, "completionTokens"),
            nullish(js::get(&tk, "completion_tokens"), json!("-")),
        );
        let status = or_else(js::get(r, "status"), json!("-"));
        logs.push(Value::String(format!(
            "{} | {} | {} | {} | {} | {} | {}",
            ts,
            js::to_string(&m),
            js::to_string(&p),
            js::to_string(&account),
            js::to_string(&sent),
            js::to_string(&received),
            js::to_string(&status)
        )));
    }
    Ok(Value::Array(logs))
}

/// usageRepo.js:338-346 `loadDaysInRange(adapter, maxDays)`.
fn load_days_in_range(ctx: &Ctx<'_>, max_days: Option<f64>) -> Result<Vec<Value>> {
    let Some(max_days) = max_days else {
        return ctx.adapter.all(
            "SELECT dateKey, data FROM usageDaily ORDER BY dateKey ASC",
            &[],
        );
    };
    let today = ctx.clock.new_date();
    let (year, month_index, day, ..) = js::local_parts(today);
    // `new Date(year, monthIndex, day - maxDays + 1)`: the calendar day, as `Date` normalises it.
    let days = js::days_from_civil(year, month_index + 1, day) - (max_days as i64 - 1);
    let cutoff_key = date_key_of(js::local_ms_of_days(days));
    ctx.adapter.all(
        "SELECT dateKey, data FROM usageDaily WHERE dateKey >= ? ORDER BY dateKey ASC",
        &[json!(cutoff_key)],
    )
}

/// The five fields every counter of the stats carries, as `{ ...vals }` of usageRepo.js:70.
fn counter(requests: f64, prompt: f64, completion: f64, cached: f64, cost: f64) -> Value {
    json!({
        "requests": js::number(requests),
        "promptTokens": js::number(prompt),
        "completionTokens": js::number(completion),
        "cachedTokens": js::number(cached),
        "cost": js::number(cost),
    })
}

/// `obj[key].field += source.field || 0` for the five counter fields of a stored day entry.
/// `source` comes from the stored summary: a `null` entry throws as its property read does.
fn add_counter_fields(obj: &mut Value, source: &Value) -> std::result::Result<(), Error> {
    for field in [
        "requests",
        "promptTokens",
        "completionTokens",
        "cachedTokens",
        "cost",
    ] {
        let increment = or_else(property(source, field)?, json!(0));
        add_field(obj, field, &increment);
    }
    Ok(())
}

/// `if (dateKey > (entry.lastUsed || "")) entry.lastUsed = dateKey`.
fn touch_last_used(entry: &mut Value, date_key: &str) {
    let last = or_else(js::get(entry, "lastUsed"), json!(""));
    if date_key > js::to_string(&last).as_str() {
        entry["lastUsed"] = json!(date_key);
    }
}

/// `new Date(a) > new Date(b)`.
fn later_than(a: &Value, b: &Value) -> bool {
    let (x, y) = (date_instant(a), date_instant(b));
    x.is_finite() && y.is_finite() && x > y
}

/// `usageStart(period)`: calendar days in local time, except for the rolling 24 hours.
fn usage_start(ctx: &Ctx<'_>, period: &Value) -> Result<String> {
    let period_name = js::to_string(period);
    if period_name == "all" {
        return Ok(String::new());
    }
    if period_name == "24h" {
        let length = js::to_number(&period_ms(period)) as i64;
        return Ok(js::iso_string(ctx.clock.date_now() - length));
    }
    let (year, month_index, day, ..) = js::local_parts(ctx.clock.new_date());
    let days = match period_name.as_str() {
        "today" => 1,
        "7d" => 7,
        "30d" => 30,
        "60d" => 60,
        _ => return Err(Error::named("RangeError", "Invalid time value", json!({}))),
    };
    let first = js::days_from_civil(year, month_index + 1, day) - (days - 1);
    Ok(js::iso_string(js::local_ms_of_days(first)))
}

/// `getKeyUsage(period, keyId)`: one row per saved API key, also for a key without requests.
fn get_key_usage(ctx: &Ctx<'_>, period: Option<&Value>, key_id: &Value) -> Result<Value> {
    let default = json!("7d");
    let mut params = vec![json!(usage_start(ctx, period.unwrap_or(&default))?)];
    let mut only = "";
    if !key_id.is_null() {
        only = "WHERE k.id = ?";
        params.push(key_id.clone());
    }
    // The time predicate stays in the join: a key without requests still has a row.
    let query = format!(
        "SELECT k.id AS keyId, k.name AS keyName, COUNT(h.id) AS requests,
            COALESCE(SUM(h.promptTokens), 0) AS promptTokens,
            COALESCE(SUM(h.completionTokens), 0) AS completionTokens,
            COALESCE(SUM(h.cost), 0) AS cost, MAX(h.timestamp) AS lastUsed
     FROM apiKeys k
     LEFT JOIN usageHistory h ON h.apiKey = k.key AND h.timestamp >= ?
     {only}
     GROUP BY k.id, k.name ORDER BY k.createdAt, k.id"
    );
    Ok(Value::Array(ctx.adapter.all(&query, &params)?))
}

/// `getUsageStats(period, keyId)`: with a key id only the requests of that key; `null` for an
/// unknown one.
pub fn get_usage_stats(ctx: &Ctx<'_>, period: Option<&Value>, key_id: &Value) -> Result<Value> {
    let period = period.cloned().unwrap_or(json!("all"));
    // usageRepo.js:357-360
    let mut connection_map = Map::new();
    if let Ok(connections) = super::connections_repo::get_provider_connections(ctx, None) {
        for c in js::for_of_value(&connections)? {
            let id = property(&c, "id")?.clone();
            let name = or_else(
                property(&c, "name")?,
                or_else(property(&c, "email")?, id.clone()),
            );
            connection_map.insert(js::to_string(&id), name);
        }
    }
    // usageRepo.js:362-366
    let mut node_names = Map::new();
    if let Ok(nodes) = super::nodes_repo::get_provider_nodes(ctx, None)
        && let Ok(items) = js::for_of_value(&nodes)
    {
        for n in items {
            let id = js::get(&n, "id");
            let name = js::get(&n, "name");
            if js::truthy(id) && js::truthy(name) {
                node_names.insert(js::to_string(id), name.clone());
            }
        }
    }
    // usageRepo.js:368-373
    let mut api_key_map = Map::new();
    let mut selected = Value::Null;
    let keys = match super::api_keys_repo::get_api_keys(ctx) {
        Err(error) if !key_id.is_null() => return Err(error),
        keys => keys,
    };
    if let Ok(keys) = keys {
        for k in js::for_of_value(&keys)? {
            if !key_id.is_null() && selected.is_null() && js::get(&k, "id") == key_id {
                selected = k.clone();
            }
            let key = property(&k, "key")?;
            if js::truthy(key) {
                let Some(text) = key.as_str() else {
                    return Err(type_error("k.key.trim is not a function"));
                };
                api_key_map.insert(
                    js::trim(text).to_string(),
                    json!({
                        "name": property(&k, "name")?,
                        "id": property(&k, "id")?,
                        "createdAt": property(&k, "createdAt")?,
                    }),
                );
            }
        }
    }
    if !key_id.is_null() && !js::truthy(js::get(&selected, "key")) {
        return Ok(Value::Null);
    }
    let is_selected = !selected.is_null();
    let key_params: Vec<Value> = selected.get("key").cloned().into_iter().collect();
    let null = Value::Null;
    let node_name = |provider: &Value| -> Value {
        or_else(
            node_names.get(&js::to_string(provider)).unwrap_or(&null),
            provider.clone(),
        )
    };
    let account_name = |connection_id: &str| -> Result<Value> {
        match connection_map.get(connection_id) {
            Some(name) if js::truthy(name) => Ok(name.clone()),
            _ => Ok(Value::String(format!(
                "Account {}...",
                utf16_slice(connection_id, 0, 8)
            ))),
        }
    };
    // usageRepo.js:375-397
    let only = if is_selected { "WHERE apiKey = ?" } else { "" };
    let query = format!(
        "SELECT timestamp, provider, model, tokens, status FROM usageHistory {only} ORDER BY id DESC LIMIT 100"
    );
    let recent_rows = ctx.adapter.all(&query, &key_params)?;
    let mut recent_requests: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for r in &recent_rows {
        let t = or_else(
            &helpers::parse_json(js::get(r, "tokens"), &json!({})),
            json!({}),
        );
        let prompt = first_truthy(&t, "prompt_tokens", "input_tokens");
        let completion = first_truthy(&t, "completion_tokens", "output_tokens");
        let entry = json!({
            "timestamp": r.get("timestamp"),
            "model": r.get("model"),
            "provider": or_else(r.get("provider").unwrap_or(&null), json!("")),
            "promptTokens": prompt,
            "completionTokens": completion,
            "cachedTokens": first_truthy(&t, "cached_tokens", "cache_read_input_tokens"),
            "status": or_else(r.get("status").unwrap_or(&null), json!("ok")),
        });
        let (p, c) = (
            js::get(&entry, "promptTokens"),
            js::get(&entry, "completionTokens"),
        );
        if p.as_f64() == Some(0.0) && c.as_f64() == Some(0.0) {
            continue;
        }
        let timestamp = js::get(&entry, "timestamp").clone();
        let minute = if js::truthy(&timestamp) {
            match timestamp.as_str() {
                Some(text) => utf16_slice(text, 0, 16),
                None => return Err(type_error("e.timestamp.slice is not a function")),
            }
        } else {
            String::new()
        };
        let key = format!(
            "{}|{}|{}|{}|{minute}",
            js::to_string(js::get(&entry, "model")),
            js::to_string(js::get(&entry, "provider")),
            js::to_string(p),
            js::to_string(c),
        );
        if seen.insert(key) {
            recent_requests.push(entry);
        }
    }
    recent_requests.truncate(20);
    // usageRepo.js:399-408: `errorProvider` reads the clock once, after the recent requests.
    let (error_provider, error_ts) = last_error_provider();
    let error_provider = if !is_selected && ctx.clock.date_now() - error_ts < 10_000 {
        error_provider
    } else {
        String::new()
    };
    // Live requests and errors are global: they cannot be given to one key.
    let pending = if is_selected {
        json!({"byAccount": {}, "byModel": {}})
    } else {
        super::usage_repo::pending_requests()
    };
    let mut stats = json!({
        "totalRequests": 0,
        "totalPromptTokens": 0, "totalCompletionTokens": 0, "totalCachedTokens": 0, "totalCost": 0,
        "byProvider": {}, "byModel": {}, "byAccount": {}, "byApiKey": {}, "byEndpoint": {},
        "last10Minutes": [],
        "pending": pending,
        "activeRequests": [],
        "recentRequests": recent_requests,
        "errorProvider": error_provider,
    });
    // usageRepo.js:410-423
    if !is_selected {
        stats["activeRequests"] =
            Value::Array(active_requests_of(&Value::Object(connection_map.clone())));
    }
    // usageRepo.js:425-448: ten one-minute buckets ending at the current minute.
    let now = ctx.clock.new_date();
    let current_minute_start = (math_floor(now as f64 / 60_000.0) * 60_000.0) as i64;
    let ten_minutes_ago = current_minute_start - 9 * 60_000;
    let mut buckets: Vec<(i64, usize)> = Vec::new();
    for i in 0..10 {
        let ts = current_minute_start - (9 - i) * 60_000;
        buckets.push((ts, i as usize));
        let bucket = json!({ "requests": 0, "promptTokens": 0, "completionTokens": 0, "cost": 0 });
        if let Some(list) = stats["last10Minutes"].as_array_mut() {
            list.push(bucket);
        }
    }
    let and_only = if is_selected { "AND apiKey = ?" } else { "" };
    let query = format!(
        "SELECT timestamp, promptTokens, completionTokens, cost FROM usageHistory WHERE timestamp >= ? AND timestamp <= ? {and_only}"
    );
    let mut params = vec![
        json!(js::iso_string(ten_minutes_ago)),
        json!(js::iso_string(now)),
    ];
    params.extend(key_params.iter().cloned());
    let recent10 = ctx.adapter.all(&query, &params)?;
    for r in &recent10 {
        let tt = date_instant(js::get(r, "timestamp"));
        let minute_start = (math_floor(tt / 60_000.0) * 60_000.0) as i64;
        if let Some((_, index)) = buckets.iter().find(|(ts, _)| *ts == minute_start) {
            let bucket = &mut stats["last10Minutes"][*index];
            add_field(bucket, "requests", &json!(1));
            add_field(
                bucket,
                "promptTokens",
                &or_else(js::get(r, "promptTokens"), json!(0)),
            );
            add_field(
                bucket,
                "completionTokens",
                &or_else(js::get(r, "completionTokens"), json!(0)),
            );
            add_field(bucket, "cost", &or_else(js::get(r, "cost"), json!(0)));
        }
    }
    // usageRepo.js:450-676
    let use_daily_summary = !is_selected && period != json!("24h") && period != json!("today");
    if use_daily_summary {
        // `{ "7d": 7, "30d": 30, "60d": 60 }[period] || null`
        let max_days = match js::to_string(&period).as_str() {
            "7d" => Some(7.0),
            "30d" => Some(30.0),
            "60d" => Some(60.0),
            _ => None,
        };
        let day_rows = load_days_in_range(ctx, max_days)?;
        for dr in &day_rows {
            let date_key = js::to_string(js::get(dr, "dateKey"));
            let day = helpers::parse_json(js::get(dr, "data"), &json!({}));
            // usageRepo.js:460-463
            for (field, source) in [
                ("totalPromptTokens", "promptTokens"),
                ("totalCompletionTokens", "completionTokens"),
                ("totalCachedTokens", "cachedTokens"),
                ("totalCost", "cost"),
            ] {
                add_field(
                    &mut stats,
                    field,
                    &or_else(property(&day, source)?, json!(0)),
                );
            }
            // usageRepo.js:465-472
            let by_provider = or_else(property(&day, "byProvider")?, json!({}));
            if let Some(providers) = by_provider.as_object() {
                for (prov, p) in providers {
                    let entry = entry_or_insert(&mut stats["byProvider"], prov, || {
                        counter(0.0, 0.0, 0.0, 0.0, 0.0)
                    });
                    add_counter_fields(entry, p)?;
                }
            }
            // usageRepo.js:474-488
            let by_model = or_else(property(&day, "byModel")?, json!({}));
            if let Some(models) = by_model.as_object() {
                for (mk, m) in models {
                    let raw_model = or_else(
                        property(m, "rawModel")?,
                        json!(mk.split('|').next().unwrap_or("")),
                    );
                    let provider = or_else(
                        property(m, "provider")?,
                        or_else(
                            &mk.split('|').nth(1).map(Value::from).unwrap_or(Value::Null),
                            json!(""),
                        ),
                    );
                    let stats_key = if js::truthy(&provider) {
                        format!(
                            "{} ({})",
                            js::to_string(&raw_model),
                            js::to_string(&provider)
                        )
                    } else {
                        js::to_string(&raw_model)
                    };
                    let display = node_name(&provider);
                    let entry = entry_or_insert(&mut stats["byModel"], &stats_key, || {
                        json!({
                            "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                            "rawModel": raw_model, "provider": display, "lastUsed": date_key,
                        })
                    });
                    add_counter_fields(entry, m)?;
                    touch_last_used(entry, &date_key);
                }
            }
            // usageRepo.js:490-505
            let by_account = or_else(property(&day, "byAccount")?, json!({}));
            if let Some(accounts) = by_account.as_object() {
                for (conn_id, a) in accounts {
                    let name = account_name(conn_id)?;
                    let raw_model = or_else(property(a, "rawModel")?, json!(""));
                    let provider = or_else(property(a, "provider")?, json!(""));
                    let display = node_name(&provider);
                    let account_key = format!(
                        "{} ({} - {})",
                        js::to_string(&raw_model),
                        js::to_string(&provider),
                        js::to_string(&name)
                    );
                    let conn_id = json!(conn_id);
                    let entry = entry_or_insert(&mut stats["byAccount"], &account_key, || {
                        json!({
                            "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                            "rawModel": raw_model, "provider": display, "connectionId": conn_id,
                            "accountName": name, "lastUsed": date_key,
                        })
                    });
                    add_counter_fields(entry, a)?;
                    touch_last_used(entry, &date_key);
                }
            }
            // usageRepo.js:507-525
            let by_api_key = or_else(property(&day, "byApiKey")?, json!({}));
            if let Some(keys) = by_api_key.as_object() {
                for (ak_key, ak) in keys {
                    let raw_model = or_else(property(ak, "rawModel")?, json!(""));
                    let provider = or_else(property(ak, "provider")?, json!(""));
                    let display = node_name(&provider);
                    // usageRepo.js:511: `ak.apiKey ? ak.apiKey.trim() : null` (throws on a
                    // non-string key: the original's bug).
                    let api_key = property(ak, "apiKey")?;
                    let api_key_val = if js::truthy(api_key) {
                        match api_key.as_str() {
                            Some(text) => Value::String(js::trim(text).to_string()),
                            None => return Err(type_error("ak.apiKey.trim is not a function")),
                        }
                    } else {
                        Value::Null
                    };
                    let key_info = if js::truthy(&api_key_val) {
                        api_key_map
                            .get(api_key_val.as_str().unwrap_or(""))
                            .cloned()
                            .unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    };
                    let masked = mask_api_key(&api_key_val);
                    let key_name = or_else(
                        js::get(&key_info, "name"),
                        if js::truthy(&api_key_val) {
                            or_else(
                                &masked,
                                Value::String(format!(
                                    "{}...",
                                    utf16_slice(api_key_val.as_str().unwrap_or(""), 0, 8)
                                )),
                            )
                        } else {
                            json!("Local (No API Key)")
                        },
                    );
                    let api_key_key = or_else(&masked, json!("local-no-key"));
                    let entry = entry_or_insert(&mut stats["byApiKey"], ak_key, || {
                        json!({
                            "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                            "rawModel": raw_model, "provider": display, "apiKeyMasked": masked,
                            "keyName": key_name, "apiKeyKey": api_key_key, "lastUsed": date_key,
                        })
                    });
                    add_counter_fields(entry, ak)?;
                    touch_last_used(entry, &date_key);
                }
            }
            // usageRepo.js:527-541
            let by_endpoint = or_else(property(&day, "byEndpoint")?, json!({}));
            if let Some(endpoints) = by_endpoint.as_object() {
                for (ep_key, ep) in endpoints {
                    let endpoint = or_else(
                        property(ep, "endpoint")?,
                        or_else(
                            &ep_key
                                .split('|')
                                .next()
                                .map(Value::from)
                                .unwrap_or(Value::Null),
                            json!("Unknown"),
                        ),
                    );
                    let raw_model = or_else(property(ep, "rawModel")?, json!(""));
                    let provider = or_else(property(ep, "provider")?, json!(""));
                    let display = node_name(&provider);
                    let entry = entry_or_insert(&mut stats["byEndpoint"], ep_key, || {
                        json!({
                            "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                            "endpoint": endpoint, "rawModel": raw_model, "provider": display,
                            "lastUsed": date_key,
                        })
                    });
                    add_counter_fields(entry, ep)?;
                    touch_last_used(entry, &date_key);
                }
            }
        }
        // usageRepo.js:544-576: precise `lastUsed` timestamps from the recent history. Two clock
        // reads, in this order: the period bound (only with a period), then the overlay window.
        let overlay_window_ms = 2.0 * DAY_MS;
        let bound = match max_days {
            Some(days) => ctx.clock.date_now() as f64 - days * DAY_MS,
            None => 0.0,
        };
        let overlay_cutoff = bound.max(ctx.clock.date_now() as f64 - overlay_window_ms);
        let hist_rows = ctx.adapter.all(
            "SELECT timestamp, provider, model, connectionId, apiKey, endpoint FROM usageHistory WHERE timestamp >= ?",
            &[Value::String(js::iso_string(overlay_cutoff as i64))],
        )?;
        for e in &hist_rows {
            let ts = js::get(e, "timestamp").clone();
            let model = js::get(e, "model");
            let provider = js::get(e, "provider").clone();
            let provider_or_unknown = or_else(&provider, json!("unknown"));
            let model_key = if js::truthy(&provider) {
                format!("{} ({})", js::to_string(model), js::to_string(&provider))
            } else {
                js::to_string(model)
            };
            if let Some(entry @ Value::Object(_)) = stats["byModel"].get_mut(&model_key)
                && later_than(&ts, js::get(entry, "lastUsed"))
            {
                entry["lastUsed"] = ts.clone();
            }
            let connection_id = js::get(e, "connectionId").clone();
            if js::truthy(&connection_id) {
                let name = account_name(&js::to_string(&connection_id))?;
                let account_key = format!(
                    "{} ({} - {})",
                    js::to_string(model),
                    js::to_string(&provider),
                    js::to_string(&name)
                );
                if let Some(entry @ Value::Object(_)) = stats["byAccount"].get_mut(&account_key)
                    && later_than(&ts, js::get(entry, "lastUsed"))
                {
                    entry["lastUsed"] = ts.clone();
                }
            }
            let api_key = js::get(e, "apiKey").clone();
            let api_key_key = if js::truthy(&api_key) && api_key.is_string() {
                format!(
                    "{}|{}|{}",
                    js::to_string(&api_key),
                    js::to_string(model),
                    js::to_string(&provider_or_unknown)
                )
            } else {
                "local-no-key".to_string()
            };
            if let Some(entry @ Value::Object(_)) = stats["byApiKey"].get_mut(&api_key_key)
                && later_than(&ts, js::get(entry, "lastUsed"))
            {
                entry["lastUsed"] = ts.clone();
            }
            let endpoint = or_else(js::get(e, "endpoint"), json!("Unknown"));
            let endpoint_key = format!(
                "{}|{}|{}",
                js::to_string(&endpoint),
                js::to_string(model),
                js::to_string(&provider_or_unknown)
            );
            if let Some(entry @ Value::Object(_)) = stats["byEndpoint"].get_mut(&endpoint_key)
                && later_than(&ts, js::get(entry, "lastUsed"))
            {
                entry["lastUsed"] = ts.clone();
            }
        }
    } else {
        // 24h, today and every report for one key, from the live history: the daily totals do not
        // keep the connection and endpoint of a key.
        let query = format!(
            "SELECT timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, tokens FROM usageHistory WHERE timestamp >= ? {and_only}"
        );
        let mut params = vec![json!(usage_start(ctx, &period)?)];
        params.extend(key_params);
        let filtered = ctx.adapter.all(&query, &params)?;
        for r in &filtered {
            let tokens = or_else(
                &helpers::parse_json(js::get(r, "tokens"), &json!({})),
                json!({}),
            );
            let prompt = or_else(
                &first_truthy(&tokens, "prompt_tokens", "input_tokens"),
                or_else(js::get(r, "promptTokens"), json!(0)),
            );
            let completion = or_else(
                &first_truthy(&tokens, "completion_tokens", "output_tokens"),
                or_else(js::get(r, "completionTokens"), json!(0)),
            );
            let cached = first_truthy(&tokens, "cached_tokens", "cache_read_input_tokens");
            let entry_cost = or_else(js::get(r, "cost"), json!(0));
            let row = |key: &str| js::get(r, key).clone();
            let provider = row("provider");
            let model = row("model");
            let display = node_name(&provider);
            // usageRepo.js:600-603
            for (field, value) in [
                ("totalPromptTokens", &prompt),
                ("totalCompletionTokens", &completion),
                ("totalCachedTokens", &cached),
                ("totalCost", &entry_cost),
            ] {
                add_field(&mut stats, field, value);
            }
            // usageRepo.js:605-610
            let provider_key = js::to_string(&provider);
            let entry = entry_or_insert(&mut stats["byProvider"], &provider_key, || {
                counter(0.0, 0.0, 0.0, 0.0, 0.0)
            });
            add_field(entry, "requests", &json!(1));
            for (field, value) in [
                ("promptTokens", &prompt),
                ("completionTokens", &completion),
                ("cachedTokens", &cached),
                ("cost", &entry_cost),
            ] {
                add_field(entry, field, value);
            }
            // usageRepo.js:612-621
            let model_key = if js::truthy(&provider) {
                format!("{} ({})", js::to_string(&model), js::to_string(&provider))
            } else {
                js::to_string(&model)
            };
            let timestamp = row("timestamp");
            let entry = entry_or_insert(&mut stats["byModel"], &model_key, || {
                json!({
                    "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                    "rawModel": model, "provider": display, "lastUsed": timestamp,
                })
            });
            add_field(entry, "requests", &json!(1));
            for (field, value) in [
                ("promptTokens", &prompt),
                ("completionTokens", &completion),
                ("cachedTokens", &cached),
                ("cost", &entry_cost),
            ] {
                add_field(entry, field, value);
            }
            if later_than(&timestamp, js::get(entry, "lastUsed")) {
                entry["lastUsed"] = timestamp.clone();
            }
            // usageRepo.js:623-635
            let connection_id = row("connectionId");
            if js::truthy(&connection_id) {
                let name = account_name(&js::to_string(&connection_id))?;
                let account_key = format!(
                    "{} ({} - {})",
                    js::to_string(&model),
                    js::to_string(&provider),
                    js::to_string(&name)
                );
                let entry = entry_or_insert(&mut stats["byAccount"], &account_key, || {
                    json!({
                        "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                        "rawModel": model, "provider": display, "connectionId": connection_id,
                        "accountName": name, "lastUsed": timestamp,
                    })
                });
                add_field(entry, "requests", &json!(1));
                for (field, value) in [
                    ("promptTokens", &prompt),
                    ("completionTokens", &completion),
                    ("cachedTokens", &cached),
                    ("cost", &entry_cost),
                ] {
                    add_field(entry, field, value);
                }
                if later_than(&timestamp, js::get(entry, "lastUsed")) {
                    entry["lastUsed"] = timestamp.clone();
                }
            }
            // usageRepo.js:637-658
            let api_key = row("apiKey");
            if js::truthy(&api_key) && api_key.is_string() {
                let api_key_val =
                    Value::String(js::trim(api_key.as_str().unwrap_or("")).to_string());
                let key_info = api_key_map
                    .get(api_key_val.as_str().unwrap_or(""))
                    .cloned()
                    .unwrap_or(Value::Null);
                let masked = mask_api_key(&api_key_val);
                let key_name = or_else(
                    js::get(&key_info, "name"),
                    or_else(
                        &masked,
                        Value::String(format!(
                            "{}...",
                            utf16_slice(api_key.as_str().unwrap_or(""), 0, 8)
                        )),
                    ),
                );
                let provider_or_unknown = or_else(&provider, json!("unknown"));
                // A report for one key names it by its public id, never by the key.
                let ak_key = format!(
                    "{}|{}|{}",
                    js::to_string(if is_selected { key_id } else { &api_key }),
                    js::to_string(&model),
                    js::to_string(&provider_or_unknown)
                );
                let entry = entry_or_insert(&mut stats["byApiKey"], &ak_key, || {
                    json!({
                        "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                        "rawModel": model, "provider": display, "apiKeyMasked": masked,
                        "keyName": key_name, "apiKeyKey": masked, "lastUsed": timestamp,
                    })
                });
                add_field(entry, "requests", &json!(1));
                for (field, value) in [
                    ("promptTokens", &prompt),
                    ("completionTokens", &completion),
                    ("cachedTokens", &cached),
                    ("cost", &entry_cost),
                ] {
                    add_field(entry, field, value);
                }
                if later_than(&timestamp, js::get(entry, "lastUsed")) {
                    entry["lastUsed"] = timestamp.clone();
                }
            } else {
                let model = model.clone();
                let entry = entry_or_insert(&mut stats["byApiKey"], "local-no-key", || {
                    json!({
                        "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                        "rawModel": model, "provider": display, "apiKeyMasked": Value::Null,
                        "keyName": "Local (No API Key)", "apiKeyKey": "local-no-key", "lastUsed": timestamp,
                    })
                });
                add_field(entry, "requests", &json!(1));
                for (field, value) in [
                    ("promptTokens", &prompt),
                    ("completionTokens", &completion),
                    ("cachedTokens", &cached),
                    ("cost", &entry_cost),
                ] {
                    add_field(entry, field, value);
                }
                if later_than(&timestamp, js::get(entry, "lastUsed")) {
                    entry["lastUsed"] = timestamp.clone();
                }
            }
            // usageRepo.js:660-667
            let endpoint = or_else(&row("endpoint"), json!("Unknown"));
            let provider_or_unknown = or_else(&provider, json!("unknown"));
            let ep_key = format!(
                "{}|{}|{}",
                js::to_string(&endpoint),
                js::to_string(&model),
                js::to_string(&provider_or_unknown)
            );
            let entry = entry_or_insert(&mut stats["byEndpoint"], &ep_key, || {
                json!({
                    "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
                    "endpoint": endpoint, "rawModel": model, "provider": display, "lastUsed": timestamp,
                })
            });
            add_field(entry, "requests", &json!(1));
            for (field, value) in [
                ("promptTokens", &prompt),
                ("completionTokens", &completion),
                ("cachedTokens", &cached),
                ("cost", &entry_cost),
            ] {
                add_field(entry, field, value);
            }
            if later_than(&timestamp, js::get(entry, "lastUsed")) {
                entry["lastUsed"] = timestamp.clone();
            }
        }
    }
    // usageRepo.js:671
    let mut total = json!(0);
    if let Some(providers) = stats["byProvider"].as_object() {
        for p in providers.values() {
            total = js_add(&total, &or_else(js::get(p, "requests"), json!(0)));
        }
    }
    stats["totalRequests"] = total;
    Ok(stats)
}

/// usageRepo.js:675-775
pub fn get_chart_data(ctx: &Ctx<'_>, period: Option<&Value>) -> Result<Value> {
    let now = ctx.clock.date_now();
    let period = period.cloned().unwrap_or(json!("7d"));
    let (bucket_count, bucket_ms): (i64, i64) = match js::to_string(&period).as_str() {
        "today" | "24h" => (24, 3_600_000),
        "all" => (0, 0),
        "7d" => (7, 0),
        "30d" => (30, 0),
        _ => (60, 0),
    };
    let is = |name: &str| js::to_string(&period) == name;
    if is("today") || is("24h") {
        // usageRepo.js:679-704 (today) and 706-726 (24h)
        let (start_time, end_time_exclusive, start_iso) = if is("today") {
            let start = start_of_local_day(ctx.clock.new_date());
            (
                start,
                Some(start + bucket_count * bucket_ms),
                js::iso_string(start),
            )
        } else {
            let start = now - bucket_count * bucket_ms;
            (start, None, js::iso_string(start))
        };
        let mut buckets: Vec<Value> = (0..bucket_count)
            .map(|i| {
                json!({
                    "label": time_label(start_time + i * bucket_ms),
                    "tokens": 0, "cost": 0, "requests": 0,
                })
            })
            .collect();
        let rows = ctx.adapter.all(
            "SELECT timestamp, promptTokens, completionTokens, cost FROM usageHistory WHERE timestamp >= ?",
            &[Value::String(start_iso)],
        )?;
        for r in &rows {
            let t = date_instant(js::get(r, "timestamp"));
            if t < start_time as f64 {
                continue;
            }
            match end_time_exclusive {
                Some(end) if t >= end as f64 => continue,
                None if t > now as f64 => continue,
                _ => {}
            }
            let index = math_floor((t - start_time as f64) / bucket_ms as f64);
            let index = if end_time_exclusive.is_some() {
                index
            } else {
                index.min(bucket_count as f64 - 1.0)
            };
            if let Some(bucket) = buckets.get_mut(index as usize) {
                add_field(
                    bucket,
                    "tokens",
                    &js_add(
                        &or_else(js::get(r, "promptTokens"), json!(0)),
                        &or_else(js::get(r, "completionTokens"), json!(0)),
                    ),
                );
                add_field(bucket, "cost", &or_else(js::get(r, "cost"), json!(0)));
                add_field(bucket, "requests", &json!(1));
            }
        }
        return Ok(Value::Array(buckets));
    }
    if is("all") {
        // usageRepo.js:730-753
        let day_rows = load_days_in_range(ctx, None)?;
        if day_rows.is_empty() {
            return Ok(json!([]));
        }
        let mut day_map = Map::new();
        for r in &day_rows {
            day_map.insert(
                js::to_string(js::get(r, "dateKey")),
                helpers::parse_json(js::get(r, "data"), &json!({})),
            );
        }
        let first_key = js::to_string(js::get(&day_rows[0], "dateKey"));
        let earliest = date_instant(&Value::String(format!("{first_key}T00:00:00")));
        let today = start_of_local_day(ctx.clock.new_date()) as f64;
        let diff_days = (math_round((today - earliest) / DAY_MS) + 1.0).max(1.0) as i64;
        let (year, month_index, day, ..) = js::local_parts(earliest as i64);
        let earliest_days = js::days_from_civil(year, month_index + 1, day);
        let mut out = Vec::new();
        for i in 0..diff_days {
            let d = js::local_ms_of_days(earliest_days + i);
            let date_key = date_key_of(d);
            let day_data = day_map.get(&date_key).cloned().unwrap_or(Value::Null);
            let (tokens, cost, requests) = if js::truthy(&day_data) {
                (
                    js_add(
                        &or_else(js::get(&day_data, "promptTokens"), json!(0)),
                        &or_else(js::get(&day_data, "completionTokens"), json!(0)),
                    ),
                    or_else(js::get(&day_data, "cost"), json!(0)),
                    or_else(js::get(&day_data, "requests"), json!(0)),
                )
            } else {
                (json!(0), json!(0), json!(0))
            };
            out.push(json!({ "label": date_label(d), "tokens": tokens, "cost": cost, "requests": requests }));
        }
        return Ok(Value::Array(out));
    }
    // usageRepo.js:755-774
    let today_ms = ctx.clock.new_date();
    let (year, month_index, day, ..) = js::local_parts(today_ms);
    let today_days = js::days_from_civil(year, month_index + 1, day);
    let day_rows = load_days_in_range(ctx, Some(bucket_count as f64))?;
    let mut day_map = Map::new();
    for r in &day_rows {
        day_map.insert(
            js::to_string(js::get(r, "dateKey")),
            helpers::parse_json(js::get(r, "data"), &json!({})),
        );
    }
    let mut out = Vec::new();
    for i in 0..bucket_count {
        let d = js::local_ms_of_days(today_days - (bucket_count - 1 - i));
        let date_key = date_key_of(d);
        let day_data = day_map.get(&date_key).cloned().unwrap_or(Value::Null);
        let (tokens, cost, requests) = if js::truthy(&day_data) {
            (
                js_add(
                    &or_else(js::get(&day_data, "promptTokens"), json!(0)),
                    &or_else(js::get(&day_data, "completionTokens"), json!(0)),
                ),
                or_else(js::get(&day_data, "cost"), json!(0)),
                or_else(js::get(&day_data, "requests"), json!(0)),
            )
        } else {
            (json!(0), json!(0), json!(0))
        };
        out.push(
            json!({ "label": date_label(d), "tokens": tokens, "cost": cost, "requests": requests }),
        );
    }
    Ok(Value::Array(out))
}

/// Call a function of this module by its original name; `None` when it is not one of ours.
pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    // A default parameter: an explicit `undefined` is the same as no argument.
    let given = args.get(1).filter(|id| !js::is_undefined(id));
    let key_id = given.unwrap_or(&Value::Null);
    match name {
        "getUsageHistory" => Some(get_usage_history(ctx, args.first())),
        "getRecentLogs" => Some(get_recent_logs(ctx, args.first())),
        "getUsageStats" => Some(get_usage_stats(ctx, args.first(), key_id)),
        "getKeyUsage" => Some(get_key_usage(ctx, args.first(), key_id)),
        "getChartData" => Some(get_chart_data(ctx, args.first())),
        _ => None,
    }
}
