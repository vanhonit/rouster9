//! The Rust port of `open-sse/config/runtimeConfig.js`.

#![forbid(unsafe_code)]

use serde_json::{Map, Number, Value};

const DEFAULT_KEEPALIVE_TIMEOUT_MS: f64 = 4_000.0;
const RETRY_DELAY_MS: f64 = 2_000.0;

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// `envMs(raw, default)` of runtimeConfig.js:34-40 as a pure rule over the raw value:
/// unset or empty → default; `parseInt(raw, 10)` (leading whitespace, optional sign, the
/// longest ASCII digit run); `Number.isFinite(n) && n > 0` else default.
pub fn env_ms(raw: Option<&str>, default: f64) -> f64 {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return default;
    };
    let prefix = raw.trim_start();
    let mut end = 0;
    for (index, character) in prefix.char_indices() {
        if index == 0 && matches!(character, '+' | '-') {
            end = character.len_utf8();
            continue;
        }
        if character.is_ascii_digit() {
            end = index + character.len_utf8();
        } else {
            break;
        }
    }
    let Some(number) = prefix.get(..end).and_then(|text| text.parse::<f64>().ok()) else {
        return default;
    };
    if number.is_finite() && number > 0.0 {
        number
    } else {
        default
    }
}

fn parse_positive_env_ms(name: &str, default: f64) -> f64 {
    env_ms(env_value(name).as_deref(), default)
}

fn number(value: f64) -> Value {
    Number::from_f64(value).map_or_else(|| serde_json::json!({"$num": "NaN"}), Value::Number)
}

fn property(value: &Value, key: &str) -> Value {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({"$undefined": true}))
}

fn nullish(value: &Value) -> bool {
    value.is_null() || value == &serde_json::json!({"$undefined": true})
}

fn js_truthy(value: &Value) -> bool {
    if value == &serde_json::json!({"$undefined": true}) {
        return false;
    }
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut result = Map::new();
    for (key, value) in entries {
        result.insert(key.to_owned(), value);
    }
    Value::Object(result)
}

// open-sse/config/runtimeConfig.js:82-85
pub fn resolve_keep_alive_timeouts() -> Result<Value, String> {
    let timeout = parse_positive_env_ms("FETCH_KEEPALIVE_TIMEOUT_MS", DEFAULT_KEEPALIVE_TIMEOUT_MS);
    Ok(object([
        ("keepAliveTimeout", number(timeout)),
        ("keepAliveMaxTimeout", number(timeout)),
    ]))
}

// open-sse/config/runtimeConfig.js:145-151
pub fn resolve_retry_entry(entry: Value) -> Result<Value, String> {
    if nullish(&entry) {
        return Ok(object([
            ("attempts", number(0.0)),
            ("delayMs", number(RETRY_DELAY_MS)),
        ]));
    }
    if let Value::Number(value) = &entry {
        return Ok(object([
            ("attempts", Value::Number(value.clone())),
            ("delayMs", number(RETRY_DELAY_MS)),
        ]));
    }
    let attempts_value = property(&entry, "attempts");
    let attempts = if js_truthy(&attempts_value) {
        attempts_value
    } else {
        number(0.0)
    };
    let delay_value = property(&entry, "delayMs");
    let delay = if nullish(&delay_value) {
        number(RETRY_DELAY_MS)
    } else {
        delay_value
    };
    Ok(object([("attempts", attempts), ("delayMs", delay)]))
}
