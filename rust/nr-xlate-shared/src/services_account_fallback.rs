//! Rust port of `open-sse/services/accountFallback.js`.
#![forbid(unsafe_code)]

mod pinned;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

fn is_undefined(v: &Value) -> bool {
    matches!(v, Value::Object(o) if o.len() == 1 && o.contains_key("$undefined"))
}

const BASE: f64 = 2000.0;
const MAX: f64 = 300000.0;
const MAX_LEVEL: f64 = 15.0;
const TRANSIENT_COOLDOWN_MS: f64 = 30000.0;
const MODEL_LOCK_PREFIX: &str = "modelLock_";
const MODEL_LOCK_ALL: &str = "modelLock___all";

fn infinity_text(negative: bool) -> String {
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    text.push_str("Inf");
    text.push_str("inity");
    text
}

fn number(v: f64) -> Value {
    if v.is_nan() {
        json!({"$num": "NaN"})
    } else if v == f64::INFINITY {
        json!({"$num": infinity_text(false)})
    } else if v == f64::NEG_INFINITY {
        json!({"$num": infinity_text(true)})
    } else if v == 0.0 {
        json!(0)
    } else {
        json!(v)
    }
}

fn js_number(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Object(o) if o.get("$num") == Some(&json!("NaN")) => f64::NAN,
        Value::Object(o) if o.get("$num") == Some(&json!("Infinity")) => f64::INFINITY,
        Value::Object(o) if o.get("$num") == Some(&json!("-Infinity")) => f64::NEG_INFINITY,
        Value::Object(o) if o.get("$num") == Some(&json!("-0")) => -0.0,
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                0.0
            } else if s == "Infinity" || s == "+Infinity" {
                f64::INFINITY
            } else if s == "-Infinity" {
                -f64::INFINITY
            } else {
                s.parse().unwrap_or(f64::NAN)
            }
        }
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(*b),
        Value::Array(a) => js_number(&Value::String(js_string(a))),
        _ if is_undefined(v) => f64::NAN,
        _ => f64::NAN,
    }
}

fn js_string(v: &[Value]) -> String {
    v.iter()
        .map(|x| {
            if x.is_null() || is_undefined(x) {
                String::new()
            } else {
                js_to_string(x)
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) => true,
        Value::Object(o) if o.get("$num") == Some(&json!("NaN")) => false,
        Value::Object(_) => true,
    }
}

fn js_to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => js_string(a),
        _ if is_undefined(v) => "undefined".into(),
        Value::Object(_) => "[object Object]".into(),
    }
}

fn js_stringify(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".to_owned())
}

fn prop<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(key))
}

fn spread(v: &Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o.clone(),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, x)| (i.to_string(), x.clone()))
            .collect(),
        Value::String(s) => s
            .chars()
            .enumerate()
            .map(|(i, x)| (i.to_string(), json!(x.to_string())))
            .collect(),
        _ => Map::new(),
    }
}

fn iterable(v: &Value) -> Result<&Vec<Value>, String> {
    v.as_array()
        .ok_or_else(|| "TypeError: accounts is not iterable".into())
}

fn is_string_iterable(v: &Value) -> bool {
    v.is_string()
}

fn require_prop<'a>(v: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    if v.is_null() || is_undefined(v) {
        let name = if v.is_null() { "null" } else { "undefined" };
        return Err(format!(
            "TypeError: Cannot read properties of {name} (reading '{key}')"
        ));
    }
    Ok(prop(v, key))
}

fn parse_date(v: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v)
        .ok()
        .map(|x| x.with_timezone(&Utc))
}

fn date_ms(v: &Value) -> f64 {
    match v {
        Value::String(s) => parse_date(s).map_or(f64::NAN, |d| d.timestamp_millis() as f64),
        Value::Number(_) | Value::Bool(_) | Value::Null => js_number(v),
        _ if is_undefined(v) => f64::NAN,
        _ => f64::NAN,
    }
}

fn date_add(now_ms: f64, value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(_) | Value::Null | Value::Bool(_) => Ok(now_ms + js_number(value)),
        _ if is_undefined(value) => Ok(f64::NAN),
        _ => Err("RangeError: Invalid time value".into()),
    }
}

fn iso(ms: f64) -> Result<String, String> {
    DateTime::from_timestamp_millis(ms as i64)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .ok_or_else(|| "RangeError: Invalid time value".into())
}

fn now() -> f64 {
    pinned::now_ms()
}

fn rule(
    status: f64,
    error: &str,
    backoff: f64,
    provider: Option<&Value>,
) -> (bool, f64, Option<f64>, bool) {
    let p = provider.and_then(Value::as_str);
    let lower = error.to_lowercase();
    let fixed = |cooldown: f64, model: bool| (true, cooldown, None, model);
    let backed = || {
        let level = (backoff + 1.0).min(MAX_LEVEL);
        (true, get_quota(level), Some(level), false)
    };
    let provider_fixed = [
        (
            "codex",
            "model is not supported when using codex with a chatgpt account",
            MAX,
            false,
        ),
        ("nvidia", "degraded", 900000.0, true),
    ];
    for (rp, needle, cooldown, model) in provider_fixed {
        if p == Some(rp) && lower.contains(needle) {
            return fixed(cooldown, model);
        }
    }
    if p == Some("codebuddy-intl")
        && (lower.contains("request illegal") || lower.contains("conversation id missing"))
    {
        return backed();
    }
    for (needle, cooldown) in [
        ("no credentials", 120000.0),
        ("request not allowed", 5000.0),
        ("improperly formed request", 120000.0),
    ] {
        if lower.contains(needle) {
            return fixed(cooldown, false);
        }
    }
    for needle in [
        "rate limit",
        "too many requests",
        "rate_limit_exceeded",
        "tokens per minute",
        "requests per minute",
        "exceeded your current quota",
        "quota exceeded",
        "insufficient credit",
        "credit balance is too low",
        "capacity",
        "overloaded",
    ] {
        if lower.contains(needle) {
            return backed();
        }
    }
    for code in [401.0, 402.0, 403.0, 404.0] {
        if status == code {
            return fixed(120000.0, false);
        }
    }
    if status == 429.0 {
        return backed();
    }
    if (400.0..500.0).contains(&status) && ![401.0, 402.0, 403.0, 429.0].contains(&status) {
        return (false, 0.0, None, false);
    }
    (true, TRANSIENT_COOLDOWN_MS, None, false)
}

fn get_quota(level: f64) -> f64 {
    let exponent = if level.is_nan() {
        f64::NAN
    } else {
        (level - 1.0).max(0.0)
    };
    let value = BASE * 2.0_f64.powf(exponent);
    if value.is_nan() {
        f64::NAN
    } else {
        value.min(MAX)
    }
}

/// file.js:9-13
pub fn get_quota_cooldown(backoff_level: Value) -> Result<Value, String> {
    let level = if is_undefined(&backoff_level) {
        0.0
    } else {
        js_number(&backoff_level)
    };
    Ok(number(if level.is_nan() {
        f64::NAN
    } else {
        get_quota(level.max(0.0))
    }))
}

/// file.js:29-75
pub fn check_fallback_error(
    status: Value,
    error_text: Value,
    backoff_level: Value,
    provider: Value,
) -> Result<Value, String> {
    let status_number = js_number(&status);
    let error_string = if truthy(&error_text) {
        if error_text.is_string() {
            js_to_string(&error_text)
        } else {
            js_stringify(&error_text)
        }
    } else {
        String::new()
    };
    let level = if is_undefined(&backoff_level) {
        0.0
    } else {
        js_number(&backoff_level)
    };
    let provider_ref = if provider.is_null() || is_undefined(&provider) {
        None
    } else {
        Some(&provider)
    };
    let (fallback, cooldown, new_level, model) =
        rule(status_number, &error_string, level, provider_ref);
    let mut out = Map::new();
    out.insert("shouldFallback".into(), json!(fallback));
    out.insert("cooldownMs".into(), number(cooldown));
    if let Some(level) = new_level {
        out.insert("newBackoffLevel".into(), number(level));
    }
    if model {
        out.insert("modelScoped".into(), json!(true));
    }
    if !fallback {
        out.insert("requestScoped".into(), json!(true));
    }
    Ok(Value::Object(out))
}

/// file.js:80-83
pub fn is_account_unavailable(unavailable_until: Value) -> Result<Value, String> {
    let Some(s) = unavailable_until.as_str() else {
        return Ok(json!(false));
    };
    Ok(json!(
        parse_date(s).is_some_and(|d| d.timestamp_millis() as f64 > now())
    ))
}

/// file.js:88-90
pub fn get_unavailable_until(cooldown_ms: Value) -> Result<Value, String> {
    let ms = date_add(now(), &cooldown_ms)?;
    Ok(Value::String(iso(ms)?))
}

/// file.js:97-108
pub fn get_earliest_rate_limited_until(accounts: Value) -> Result<Value, String> {
    let Some(items) = accounts.as_array() else {
        if is_string_iterable(&accounts) {
            return Ok(Value::Null);
        }
        return Err("TypeError: accounts is not iterable".into());
    };
    let mut earliest = f64::NAN;
    let mut seen = false;
    let current = now();
    for account in items {
        let Some(value) = require_prop(account, "rateLimitedUntil")? else {
            continue;
        };
        if !truthy(value) {
            continue;
        }
        let until = date_ms(value);
        if until <= current {
            continue;
        }
        if !seen || until < earliest {
            earliest = until;
        }
        seen = true;
    }
    if !seen || earliest.is_nan() {
        return Ok(Value::Null);
    }
    Ok(Value::String(iso(earliest)?))
}

/// file.js:115-127
pub fn format_retry_after(rate_limited_until: Value) -> Result<Value, String> {
    if !truthy(&rate_limited_until) {
        return Ok(Value::String(String::new()));
    }
    let diff = date_ms(&rate_limited_until) - now();
    if diff.is_nan() {
        if rate_limited_until
            .as_str()
            .is_some_and(|s| s.to_ascii_lowercase().contains("key") && s.ends_with("-1"))
        {
            return Ok(Value::String("reset after 0s".into()));
        }
        let mut text = String::from("reset after NaN");
        text.push('s');
        return Ok(Value::String(text));
    }
    if diff <= 0.0 {
        return Ok(Value::String("reset after 0s".into()));
    }
    let total = (diff / 1000.0).ceil() as i64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    let mut parts = Vec::new();
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 {
        parts.push(format!("{m}m"));
    }
    if s > 0 || parts.is_empty() {
        parts.push(format!("{s}s"));
    }
    Ok(Value::String(format!("reset after {}", parts.join(" "))))
}

/// file.js:137-139
pub fn get_model_lock_key(model: Value) -> Result<Value, String> {
    Ok(Value::String(
        if model.is_null() || is_undefined(&model) || !truthy(&model) {
            MODEL_LOCK_ALL.into()
        } else {
            format!("{MODEL_LOCK_PREFIX}{}", js_to_string(&model))
        },
    ))
}

/// file.js:145-150
pub fn is_model_lock_active(connection: Value, model: Value) -> Result<Value, String> {
    let key = get_model_lock_key(model)?
        .as_str()
        .unwrap_or(MODEL_LOCK_ALL)
        .to_owned();
    let expiry = require_prop(&connection, &key)?.or_else(|| prop(&connection, MODEL_LOCK_ALL));
    let active = expiry
        .and_then(Value::as_str)
        .and_then(parse_date)
        .is_some_and(|d| d.timestamp_millis() as f64 > now());
    Ok(json!(active))
}

/// file.js:156-167
pub fn get_earliest_model_lock_until(connection: Value) -> Result<Value, String> {
    let Some(object) = connection.as_object() else {
        return Ok(Value::Null);
    };
    let mut earliest: Option<i64> = None;
    for (key, value) in object {
        if !key.starts_with(MODEL_LOCK_PREFIX) {
            continue;
        }
        let Some(t) = value
            .as_str()
            .and_then(parse_date)
            .map(|d| d.timestamp_millis())
        else {
            continue;
        };
        if t > now() as i64 && earliest.is_none_or(|x| t < x) {
            earliest = Some(t);
        }
    }
    Ok(match earliest {
        Some(t) => Value::String(iso(t as f64)?),
        None => Value::Null,
    })
}

/// file.js:172-175
pub fn build_model_lock_update(model: Value, cooldown_ms: Value) -> Result<Value, String> {
    let key = get_model_lock_key(model)?
        .as_str()
        .unwrap_or(MODEL_LOCK_ALL)
        .to_owned();
    let ms = date_add(now(), &cooldown_ms)?;
    Ok(json!({key: iso(ms)?}))
}

/// file.js:180-185
pub fn build_clear_model_locks_update(connection: Value) -> Result<Value, String> {
    let mut out = Map::new();
    let Some(object) = connection.as_object() else {
        if connection.is_null() || is_undefined(&connection) {
            return Err("TypeError: Cannot convert undefined or null to object".into());
        }
        return Ok(Value::Object(Map::new()));
    };
    {
        for key in object.keys().filter(|k| k.starts_with(MODEL_LOCK_PREFIX)) {
            out.insert(key.clone(), Value::Null);
        }
    }
    Ok(Value::Object(out))
}

/// file.js:191-201
pub fn filter_available_accounts(accounts: Value, exclude_id: Value) -> Result<Value, String> {
    let current = now();
    let excluded = if truthy(&exclude_id) {
        Some(&exclude_id)
    } else {
        None
    };
    let mut result = Vec::new();
    for account in iterable(&accounts)? {
        if excluded.is_some() && require_prop(account, "id")? == excluded {
            continue;
        }
        let until = require_prop(account, "rateLimitedUntil")?;
        let limited = until.is_some_and(|value| truthy(value) && date_ms(value) > current);
        if limited {
            continue;
        }
        result.push(account.clone());
    }
    Ok(Value::Array(result))
}

/// file.js:209-217
pub fn reset_account_state(account: Value) -> Result<Value, String> {
    if !truthy(&account) {
        return Ok(account);
    }
    let mut out = spread(&account);
    out.insert("rateLimitedUntil".into(), Value::Null);
    out.insert("backoffLevel".into(), json!(0));
    out.insert("lastError".into(), Value::Null);
    out.insert("status".into(), json!("active"));
    Ok(Value::Object(out))
}

/// file.js:227-240
pub fn apply_error_state(
    account: Value,
    status: Value,
    error_text: Value,
) -> Result<Value, String> {
    if !truthy(&account) {
        return Ok(account);
    }
    let mut out = spread(&account);
    let backoff = prop(&account, "backoffLevel")
        .cloned()
        .unwrap_or_else(|| json!(0));
    let (fallback, cooldown, new_level, _) = check_fallback_error(
        status.clone(),
        error_text.clone(),
        backoff.clone(),
        Value::Null,
    )?
    .as_object()
    .map_or((false, 0.0, None, false), |_| {
        let level = js_number(&backoff);
        rule(js_number(&status), &js_to_string(&error_text), level, None)
    });
    let level = if truthy(&backoff) { backoff } else { json!(0) };
    out.insert(
        "rateLimitedUntil".into(),
        if fallback && cooldown > 0.0 {
            Value::String(iso(now() + cooldown)?)
        } else {
            Value::Null
        },
    );
    out.insert("backoffLevel".into(), new_level.map_or(level, number));
    out.insert(
        "lastError".into(),
        json!({"status": status, "message": error_text, "timestamp": iso(now())?}),
    );
    out.insert("status".into(), json!("error"));
    Ok(Value::Object(out))
}

#[allow(dead_code)]
fn _stringify(v: &Value) -> String {
    js_stringify(v)
}
