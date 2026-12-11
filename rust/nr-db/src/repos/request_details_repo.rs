//! Port of src/lib/db/repos/requestDetailsRepo.js: the observability switch and its config
//! cache, the write buffer with its flush timer and batch size, the readers, and the exit hooks.

use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

use super::Ctx;
use crate::adapter::Adapter;
use crate::clock::{Clock, iso_of_instant};
use crate::error::{Error, Result};
use crate::services::{Deps, EnvSource};
use crate::{helpers, js, runtime};

// requestDetailsRepo.js:4-8
const DEFAULT_MAX_RECORDS: f64 = 200.0;
const DEFAULT_BATCH_SIZE: f64 = 20.0;
const DEFAULT_FLUSH_INTERVAL_MS: f64 = 5000.0;
const CONFIG_CACHE_TTL_MS: f64 = 5000.0;

/// What the module-level code reaches without an operation context: `getAdapter()`, the clock
/// and `process.env` of the first call that has them (the original's globals).
#[derive(Clone)]
struct Env {
    adapter: Arc<Adapter>,
    clock: Arc<dyn Clock>,
    deps: Arc<Deps>,
}

impl Env {
    fn of(ctx: &Ctx<'_>) -> Self {
        Self {
            adapter: Arc::clone(&ctx.adapter),
            clock: Arc::clone(&ctx.clock),
            deps: Arc::clone(&ctx.deps),
        }
    }
    /// `Date.now()`.
    fn now(&self) -> i64 {
        self.clock.date_now()
    }
}

#[derive(Clone)]
struct Config {
    enabled: bool,
    max_records: f64,
    batch_size: f64,
    flush_interval_ms: f64,
    max_json_size: f64,
}

struct State {
    // requestDetailsRepo.js:10-11
    cached_config: Option<Config>,
    cached_config_ts: i64,
    // requestDetailsRepo.js:57-59
    write_buffer: Vec<Value>,
    flush_timer: Option<u64>,
    is_flushing: bool,
    bound: Option<Env>,
    handler_ids: Vec<(&'static str, u64)>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            cached_config: None,
            cached_config_ts: 0,
            write_buffer: Vec::new(),
            flush_timer: None,
            is_flushing: false,
            bound: None,
            handler_ids: Vec::new(),
        })
    })
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn bind(ctx: &Ctx<'_>) -> Env {
    let env = Env::of(ctx);
    lock().bound = Some(env.clone());
    env
}

/// A JS number as the harness prints it: an integral value without a fraction.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// `parseInt(text, 10)`.
fn parse_int(text: &str) -> f64 {
    let trimmed = text.trim_start();
    let (sign, rest) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        _ => (1.0, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    sign * digits.parse::<f64>().unwrap_or(f64::NAN)
}

/// `settings.<setting> || parseInt(process.env.<var> || String(default), 10)`
/// (requestDetailsRepo.js:23-26, 39-42).
fn sized(settings: &Value, env: &dyn EnvSource, setting: &str, var: &str, default: f64) -> f64 {
    let value = js::get(settings, setting);
    if js::truthy(value) {
        return js::to_number(value);
    }
    let raw = match env.var(var) {
        Some(text) if !text.is_empty() => text,
        _ => format!("{default}"),
    };
    parse_int(&raw)
}

fn read_config(env: &Env) -> Result<Config> {
    // requestDetailsRepo.js:16-17
    let settings = super::settings_repo::get_settings_with(&env.adapter, env.deps.env.as_ref())?;
    // requestDetailsRepo.js:18-30: the `ENABLE_REQUEST_LOGS` branch.
    let env_source = env.deps.env.as_ref();
    let max_records = |var: &str, default: f64| {
        sized(
            &settings,
            env_source,
            "observabilityMaxRecords",
            var,
            default,
        )
    };
    if let Some(flag) = env_source.var("ENABLE_REQUEST_LOGS") {
        return Ok(Config {
            enabled: flag.to_lowercase() == "true",
            max_records: max_records("OBSERVABILITY_MAX_RECORDS", DEFAULT_MAX_RECORDS),
            batch_size: sized(
                &settings,
                env_source,
                "observabilityBatchSize",
                "OBSERVABILITY_BATCH_SIZE",
                DEFAULT_BATCH_SIZE,
            ),
            flush_interval_ms: sized(
                &settings,
                env_source,
                "observabilityFlushIntervalMs",
                "OBSERVABILITY_FLUSH_INTERVAL_MS",
                DEFAULT_FLUSH_INTERVAL_MS,
            ),
            max_json_size: sized(
                &settings,
                env_source,
                "observabilityMaxJsonSize",
                "OBSERVABILITY_MAX_JSON_SIZE",
                5.0,
            ) * 1024.0,
        });
    }
    // requestDetailsRepo.js:31-43
    let fallback = env_source.var("OBSERVABILITY_ENABLED").as_deref() != Some("false");
    let ui_flag = js::get(&settings, "enableObservability").is_boolean();
    Ok(Config {
        enabled: if ui_flag {
            js::truthy(js::get(&settings, "enableObservability"))
        } else {
            fallback
        },
        max_records: max_records("OBSERVABILITY_MAX_RECORDS", DEFAULT_MAX_RECORDS),
        batch_size: sized(
            &settings,
            env_source,
            "observabilityBatchSize",
            "OBSERVABILITY_BATCH_SIZE",
            DEFAULT_BATCH_SIZE,
        ),
        flush_interval_ms: sized(
            &settings,
            env_source,
            "observabilityFlushIntervalMs",
            "OBSERVABILITY_FLUSH_INTERVAL_MS",
            DEFAULT_FLUSH_INTERVAL_MS,
        ),
        max_json_size: sized(
            &settings,
            env_source,
            "observabilityMaxJsonSize",
            "OBSERVABILITY_MAX_JSON_SIZE",
            5.0,
        ) * 1024.0,
    })
}

/// requestDetailsRepo.js:13-55. One clock read on a cache hit, two on a miss.
fn get_observability_config(env: &Env) -> Config {
    {
        let s = lock();
        if let Some(config) = &s.cached_config {
            let now = env.now();
            if ((now - s.cached_config_ts) as f64) < CONFIG_CACHE_TTL_MS {
                return config.clone();
            }
        }
    }
    let config = read_config(env).unwrap_or(Config {
        // requestDetailsRepo.js:44-52
        enabled: false,
        max_records: DEFAULT_MAX_RECORDS,
        batch_size: DEFAULT_BATCH_SIZE,
        flush_interval_ms: DEFAULT_FLUSH_INTERVAL_MS,
        max_json_size: 5.0 * 1024.0,
    });
    let ts = env.now();
    let mut s = lock();
    s.cached_config = Some(config.clone());
    s.cached_config_ts = ts;
    config
}

/// requestDetailsRepo.js:61-69
fn sanitize_headers(headers: &Value) -> Value {
    let Value::Object(map) = headers else {
        return json!({});
    };
    const SENSITIVE: [&str; 5] = ["authorization", "x-api-key", "cookie", "token", "api-key"];
    let mut sanitized = map.clone();
    sanitized.retain(|key, _| {
        let key = key.to_lowercase();
        !SENSITIVE.iter().any(|s| key.contains(s))
    });
    Value::Object(sanitized)
}

/// `str.substring(start, end)` by UTF-16 code units.
fn utf16_substring(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let slice = &units[start.min(units.len())..end.min(units.len())];
    String::from_utf16_lossy(slice)
}

/// requestDetailsRepo.js:73-78
fn generate_detail_id(env: &Env, model: &Value) -> String {
    let timestamp = iso_of_instant(env.clock.new_date());
    let random = utf16_substring(&js::to_string_radix36(runtime::math_random()), 2, 8);
    let model_part = if js::truthy(model) {
        // `model.replace(/[^a-zA-Z0-9-]/g, "-")`: every UTF-16 unit that is not allowed.
        let units: Vec<u16> = js::to_string(model)
            .encode_utf16()
            .map(|unit| {
                let allowed =
                    unit < 128 && ((unit as u8).is_ascii_alphanumeric() || unit == b'-' as u16);
                if allowed { unit } else { b'-' as u16 }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        "unknown".to_string()
    };
    format!("{timestamp}-{random}-{model_part}")
}

/// requestDetailsRepo.js:80-86
fn truncate_field(value: &Value, max_size: f64) -> Value {
    let empty = json!({});
    let value = if js::truthy(value) { value } else { &empty };
    let text = js::stringify(value);
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() as f64 > max_size {
        json!({
            "_truncated": true,
            "_originalSize": units.len(),
            "_preview": utf16_substring(&text, 0, 200),
        })
    } else {
        value.clone()
    }
}

/// `console.error(message, error)`: the Node probe records an Error argument by its type.
fn batch_write_failed(e: &Error) {
    let text = match e.code() {
        Some(code) => format!("[object Error:{code}]"),
        None => "[object Error]".to_string(),
    };
    tracing::error!(extra = %js::stringify(&json!(text)), "{}", "[requestDetailsRepo] Batch write failed:");
}

/// A property read as V8 does it: `null` throws, anything else without the property is
/// `undefined`.
fn property<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    if value.is_null() {
        return Err(Error::named(
            "TypeError",
            format!("Cannot read properties of null (reading '{key}')"),
            json!({}),
        ));
    }
    Ok(js::get(value, key))
}

/// `item.x || null` / `item.x || {}`.
fn or_else(value: &Value, fallback: Value) -> Value {
    if js::truthy(value) {
        value.clone()
    } else {
        fallback
    }
}

/// requestDetailsRepo.js:88-141. An async function: it runs to its first `await` and goes on as
/// microtasks, which the probe drains after the operation (the event loop would).
fn flush_to_database(env: &Env) {
    let items = {
        let mut s = lock();
        if s.is_flushing || s.write_buffer.is_empty() {
            return;
        }
        s.is_flushing = true;
        std::mem::take(&mut s.write_buffer)
    };
    // requestDetailsRepo.js:96 `const db = await getAdapter();`: the first `await`.
    let env = env.clone();
    runtime::queue_microtask(move || {
        // requestDetailsRepo.js:97 `const config = await getObservabilityConfig();`
        let config = get_observability_config(&env);
        runtime::queue_microtask(move || {
            let mut items = items;
            flush_write(&env, &mut items, &config)
        });
    });
}

/// requestDetailsRepo.js:99-134: the transaction, then the `while` loop's next round.
fn flush_write(env: &Env, items: &mut [Value], config: &Config) {
    let written = env.adapter.transaction(|db| {
        for item in items.iter_mut() {
            // requestDetailsRepo.js:101-103: the id and the timestamp are made here, at flush
            // time, only when the item lacks them; `item.id` throws on a null item.
            if !js::truthy(property(item, "id")?) {
                let model = property(item, "model")?.clone();
                let id = generate_detail_id(env, &model);
                set(item, "id", Value::String(id))?;
            }
            if !js::truthy(property(item, "timestamp")?) {
                let timestamp = iso_of_instant(env.clock.new_date());
                set(item, "timestamp", Value::String(timestamp))?;
            }
            let request = property(item, "request")?;
            let headers = js::get(request, "headers");
            if js::truthy(headers) {
                // requestDetailsRepo.js:103 `item.request.headers = sanitizeHeaders(...)`: on an
                // object; a primitive `request` keeps its value (the assignment is skipped here).
                let sanitized = sanitize_headers(headers);
                if let Value::Object(fields) = item
                    && let Some(Value::Object(request_fields)) = fields.get_mut("request")
                {
                    request_fields.insert("headers".to_string(), sanitized);
                }
            }
            let get = |key: &str| js::get(item, key).clone();
            let mut record = json!({
                "id": get("id"),
                "provider": or_else(&get("provider"), Value::Null),
                "model": or_else(&get("model"), Value::Null),
                "connectionId": or_else(&get("connectionId"), Value::Null),
                "timestamp": get("timestamp"),
                "status": or_else(&get("status"), Value::Null),
                "latency": or_else(&get("latency"), json!({})),
                "tokens": or_else(&get("tokens"), json!({})),
                "request": truncate_field(&get("request"), config.max_json_size),
                "providerRequest": truncate_field(&get("providerRequest"), config.max_json_size),
                "providerResponse": truncate_field(&get("providerResponse"), config.max_json_size),
                "response": truncate_field(&get("response"), config.max_json_size),
            });
            // requestDetailsRepo.js:118 `pxpipe: item.pxpipe || undefined` (dropped by JSON).
            let pxpipe = js::get(item, "pxpipe");
            if js::truthy(pxpipe) && let Value::Object(map) = &mut record {
                map.insert("pxpipe".into(), pxpipe.clone());
            }
            db.run(
                "INSERT INTO requestDetails(id, timestamp, provider, model, connectionId, status, data) VALUES(?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET timestamp = excluded.timestamp, provider = excluded.provider, model = excluded.model, connectionId = excluded.connectionId, status = excluded.status, data = excluded.data",
                &[
                    get("id"),
                    get("timestamp"),
                    or_else(&get("provider"), Value::Null),
                    or_else(&get("model"), Value::Null),
                    or_else(&get("connectionId"), Value::Null),
                    or_else(&get("status"), Value::Null),
                    helpers::stringify_json(&record),
                ],
            )?;
        }
        // requestDetailsRepo.js:127-133: the oldest rows go when the table grew past the maximum.
        let count = db.get("SELECT COUNT(*) as c FROM requestDetails", &[])?;
        if let Some(row) = &count {
            let c = js::get(row, "c");
            if js::truthy(row) && js::to_number(c) > config.max_records {
                let excess = number(js::to_number(c) - config.max_records);
                db.run(
                    "DELETE FROM requestDetails WHERE id IN (SELECT id FROM requestDetails ORDER BY timestamp ASC LIMIT ?)",
                    &[excess],
                )?;
            }
        }
        Ok(())
    });
    // requestDetailsRepo.js:136-140
    if let Err(e) = written {
        batch_write_failed(&e);
    }
    let mut s = lock();
    if s.write_buffer.is_empty() {
        s.is_flushing = false;
    } else {
        let items = std::mem::take(&mut s.write_buffer);
        drop(s);
        // requestDetailsRepo.js:94-96: the `while` loop's next round, `await getAdapter()` again.
        let env = env.clone();
        runtime::queue_microtask(move || {
            let config = get_observability_config(&env);
            runtime::queue_microtask(move || {
                let mut items = items;
                flush_write(&env, &mut items, &config)
            });
        });
    }
}

/// `obj.key = value` on a JSON object.
fn set(target: &mut Value, key: &str, value: Value) -> Result<()> {
    if let Value::Object(map) = target {
        map.insert(key.to_string(), value);
        Ok(())
    } else {
        let kind = kind_of(target);
        Err(Error::named(
            "TypeError",
            format!("Cannot create property '{key}' on {kind}"),
            json!({}),
        ))
    }
}

fn kind_of(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => format!("boolean {b}"),
        Value::Number(n) => format!("number {n}"),
        Value::String(s) => format!("string '{s}'"),
        _ => "object".to_string(),
    }
}

/// requestDetailsRepo.js:143-160
pub fn save_request_detail(ctx: &Ctx<'_>, detail: Option<&Value>) -> Result<Value> {
    let env = bind(ctx);
    let config = get_observability_config(&env);
    if !config.enabled {
        return Ok(js::undefined());
    }
    let item = detail.cloned().unwrap_or_else(js::undefined);
    let (length, timer) = {
        let mut s = lock();
        s.write_buffer.push(item);
        (s.write_buffer.len(), s.flush_timer)
    };
    if length as f64 >= config.batch_size {
        // requestDetailsRepo.js:152
        let timer = lock().flush_timer.take();
        runtime::clear_timeout(timer);
        flush_to_database(&env);
    } else if timer.is_none() {
        // requestDetailsRepo.js:155-158
        let timer_env = env.clone();
        let delay = js::to_int32(&number(config.flush_interval_ms)) as i64;
        let clock = Arc::clone(&env.clock);
        let id = runtime::set_timeout(&clock, delay, move || {
            lock().flush_timer = None;
            flush_to_database(&timer_env);
        });
        lock().flush_timer = Some(id);
    }
    Ok(js::undefined())
}

/// `new Date(value).toISOString()` for the date filters.
fn date_to_iso(value: &Value) -> Result<String> {
    let ms = match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(text) => parse_iso_ms(text),
        _ => f64::NAN,
    };
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return Err(Error::named("RangeError", "Invalid time value", json!({})));
    }
    Ok(iso_of_instant(ms as i64))
}

/// `new Date("YYYY-MM-DD[THH:MM[:SS[.sss]]][Z|±HH:MM]")`: the instant in milliseconds (NaN when
/// the text is not a date).
fn parse_iso_ms(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let digits = |from: usize, len: usize| -> Option<i64> {
        let part = text.get(from..from + len)?;
        if part.bytes().all(|b| b.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let Some(year) = digits(0, 4) else {
        return f64::NAN;
    };
    let Some(month) = digits(5, 2).filter(|_| bytes.get(4) == Some(&b'-')) else {
        return f64::NAN;
    };
    let Some(day) = digits(8, 2).filter(|_| bytes.get(7) == Some(&b'-')) else {
        return f64::NAN;
    };
    let mut ms = days_from_civil(year, month, day) * 86_400_000;
    if let Some(hour) = digits(11, 2).filter(|_| matches!(bytes.get(10), Some(b'T' | b't' | b' ')))
    {
        let Some(minute) = digits(14, 2).filter(|_| bytes.get(13) == Some(&b':')) else {
            return f64::NAN;
        };
        let second = digits(17, 2)
            .filter(|_| bytes.get(16) == Some(&b':'))
            .unwrap_or(0);
        ms += hour * 3_600_000 + minute * 60_000 + second * 1_000;
        let mut rest = 19;
        if bytes.get(19) == Some(&b'.') {
            let frac: String = text[20..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            rest = 20 + frac.len();
            ms += (frac.parse::<f64>().unwrap_or(0.0) / 10f64.powi(frac.len() as i32) * 1_000.0)
                .round() as i64;
        }
        match text.get(rest..rest + 1) {
            Some("Z") | Some("z") => {}
            Some("+") | Some("-") if rest + 6 <= text.len() => {
                let sign = if text.as_bytes()[rest] == b'+' { -1 } else { 1 };
                let (Some(h), Some(m)) = (digits(rest + 1, 2), digits(rest + 4, 2)) else {
                    return f64::NAN;
                };
                ms += sign * (h * 3_600_000 + m * 60_000);
            }
            Some("") => {}
            _ => return f64::NAN,
        }
    }
    ms as f64
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// requestDetailsRepo.js:162-193
pub fn get_request_details(ctx: &Ctx<'_>, filter: Option<&Value>) -> Result<Value> {
    bind(ctx);
    let empty = json!({});
    let filter = filter.unwrap_or(&empty);
    let mut conds: Vec<&str> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    for (key, cond) in [
        ("provider", "provider = ?"),
        ("model", "model = ?"),
        ("connectionId", "connectionId = ?"),
        ("status", "status = ?"),
    ] {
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
    let where_sql = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let count_row = ctx.adapter.get(
        &format!("SELECT COUNT(*) as c FROM requestDetails {where_sql}"),
        &params,
    )?;
    let total_items = count_row
        .as_ref()
        .map(|row| js::get(row, "c"))
        .filter(|c| js::truthy(c))
        .map(js::to_number)
        .unwrap_or(0.0);
    let page = or_else(property(filter, "page")?, number(1.0));
    let page_size = or_else(property(filter, "pageSize")?, number(50.0));
    let page_number = js::to_number(&page);
    let page_size_number = js::to_number(&page_size);
    let total_pages = (total_items / page_size_number).ceil();
    let offset = (page_number - 1.0) * page_size_number;
    let mut query_params = params.clone();
    query_params.push(number(page_size_number));
    query_params.push(number(offset));
    let rows = ctx.adapter.all(
        &format!(
            "SELECT data FROM requestDetails {where_sql} ORDER BY timestamp DESC LIMIT ? OFFSET ?"
        ),
        &query_params,
    )?;
    let details: Vec<Value> = rows
        .iter()
        .map(|row| helpers::parse_json(js::get(row, "data"), &empty))
        .collect();
    Ok(json!({
        "details": details,
        "pagination": {
            "page": page,
            "pageSize": page_size,
            "totalItems": number(total_items),
            "totalPages": number(total_pages),
            "hasNext": js::to_number(&page) < total_pages,
            "hasPrev": js::to_number(&page) > 1.0,
        },
    }))
}

/// requestDetailsRepo.js:195-199
pub fn get_distinct_providers(ctx: &Ctx<'_>) -> Result<Value> {
    bind(ctx);
    let rows = ctx.adapter.all(
        "SELECT DISTINCT provider FROM requestDetails WHERE provider IS NOT NULL ORDER BY provider ASC",
        &[],
    )?;
    Ok(Value::Array(
        rows.iter()
            .map(|row| js::get(row, "provider").clone())
            .collect(),
    ))
}

/// requestDetailsRepo.js:201-205
pub fn get_request_detail_by_id(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    bind(ctx);
    let id = id.cloned().unwrap_or_else(js::undefined);
    let row = ctx
        .adapter
        .get("SELECT data FROM requestDetails WHERE id = ?", &[id])?;
    Ok(match row {
        Some(row) => helpers::parse_json(js::get(&row, "data"), &Value::Null),
        None => Value::Null,
    })
}

/// requestDetailsRepo.js:207-210: the synchronous part of the async handler. The flush it starts
/// goes on as microtasks: they complete when the process lives on (the `exit` event in a test)
/// and are lost when it exits meanwhile (a signal: the adapter's handler closes the database).
fn shutdown_handler() {
    let timer = lock().flush_timer.take();
    runtime::clear_timeout(timer);
    let (pending, env) = {
        let s = lock();
        (!s.write_buffer.is_empty(), s.bound.clone())
    };
    if pending && let Some(env) = env {
        flush_to_database(&env);
    }
}

/// requestDetailsRepo.js:212-224: registered when the module loads, so before the adapter's own
/// signal handlers (they come with `init`): a signal runs this one first.
pub fn ensure_shutdown_handler() {
    for (event, id) in lock().handler_ids.drain(..) {
        runtime::process_off(event, id);
    }
    let ids = [
        (
            "beforeExit",
            runtime::process_on("beforeExit", shutdown_handler),
        ),
        ("SIGINT", runtime::process_on("SIGINT", shutdown_handler)),
        ("SIGTERM", runtime::process_on("SIGTERM", shutdown_handler)),
        ("exit", runtime::process_on("exit", shutdown_handler)),
    ];
    lock().handler_ids = ids.to_vec();
}

/// Call a function of this module by its original name; `None` when it is not one of ours.
pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    match name {
        "saveRequestDetail" => Some(save_request_detail(ctx, args.first())),
        "getRequestDetails" => Some(get_request_details(ctx, args.first())),
        "getRequestDetailById" => Some(get_request_detail_by_id(ctx, args.first())),
        "getDistinctProviders" => Some(get_distinct_providers(ctx)),
        _ => None,
    }
}
