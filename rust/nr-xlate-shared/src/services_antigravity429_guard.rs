//! Port of `open-sse/services/antigravity429Guard.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;

const BASE: f64 = 120_000.0;
const MAX_BLOCK: f64 = 1_800_000.0;
const STRIKE_WINDOW: f64 = 3_600_000.0;
const MARKER: &str = "9router is not resending it to Antigravity";

#[derive(Clone)]
struct Refusal {
    key: String,
    blocked_until: Value,
    strikes: f64,
}

thread_local! {
    static REFUSALS: RefCell<Vec<Refusal>> = const { RefCell::new(Vec::new()) };
    static OBJECT_KEYS: RefCell<u64> = const { RefCell::new(0) };
}

fn undefined(v: &Value) -> bool {
    crate::js::is_undefined(v)
}

fn truthy(v: &Value) -> bool {
    if undefined(v) || v.is_null() || matches!(v, Value::Bool(false)) {
        return false;
    }
    if let Some(n) = crate::js::as_number(v) {
        return n != 0.0 && !n.is_nan();
    }
    if let Value::String(s) = v {
        return !s.is_empty();
    }
    true
}

fn number(v: &Value) -> f64 {
    if let Some(n) = crate::js::as_number(v) {
        return n;
    }
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(*b),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        Value::Array(items) if items.is_empty() => 0.0,
        Value::Array(items) if items.len() == 1 => number(&items[0]),
        _ => f64::NAN,
    }
}

fn now_value(v: &Value) -> Value {
    if undefined(v) {
        crate::js::number(pinned::now_ms())
    } else {
        v.clone()
    }
}

fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(_) => crate::js::number_to_string(number(v)),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                if item.is_null() || undefined(item) {
                    String::new()
                } else {
                    js_string(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

fn key_string(v: &Value) -> String {
    match v {
        Value::String(s) => format!("s:{s}"),
        Value::Number(_) => format!("n:{}", crate::js::number_to_string(number(v))),
        Value::Bool(b) => format!("b:{b}"),
        Value::Null => "null".into(),
        Value::Array(_) | Value::Object(_) => OBJECT_KEYS.with(|counter| {
            let mut value = counter.borrow_mut();
            *value += 1;
            format!("object-{value}")
        }),
    }
}

fn primitive_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(_) | Value::Object(_) => Some(js_string(v)),
        _ => None,
    }
}

fn js_add(left: &Value, right: f64) -> Value {
    if let Some(s) = primitive_string(left) {
        Value::String(format!("{s}{}", crate::js::number_to_string(right)))
    } else {
        crate::js::number(number(left) + right)
    }
}

fn js_rel(left: &Value, right: &Value, less: bool) -> bool {
    let l = primitive_string(left);
    let r = primitive_string(right);
    match (l, r) {
        (Some(a), Some(b)) => {
            if less {
                a < b
            } else {
                a >= b
            }
        }
        _ => {
            let a = number(left);
            let b = number(right);
            if a.is_nan() || b.is_nan() {
                false
            } else if less {
                a < b
            } else {
                a >= b
            }
        }
    }
}

fn prop<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(name))
}

fn js_json_stringify(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

// open-sse/services/antigravity429Guard.js:45
pub fn get_antigravity429_request_budget(_body: Value) -> Result<Value, String> {
    Ok(json!({"max": 2, "count": 0}))
}

// open-sse/services/antigravity429Guard.js:64
pub fn fingerprint_antigravity_request(
    account_id: Value,
    envelope: Value,
) -> Result<Value, String> {
    if !truthy(&envelope) || !(envelope.is_object() || envelope.is_array()) {
        return Ok(Value::Null);
    }
    let empty_request = Value::Object(Map::new());
    let request = prop(&envelope, "request")
        .filter(|v| v.is_object() || v.is_array())
        .unwrap_or(&empty_request);
    let vals = [
        if truthy(&account_id) {
            account_id
        } else {
            Value::Null
        },
        prop(&envelope, "model")
            .filter(|v| !undefined(v))
            .cloned()
            .unwrap_or(Value::Null),
        prop(request, "systemInstruction")
            .filter(|v| !undefined(v))
            .cloned()
            .unwrap_or(Value::Null),
        prop(request, "contents")
            .filter(|v| !undefined(v))
            .cloned()
            .unwrap_or(Value::Null),
        prop(request, "tools")
            .filter(|v| !undefined(v))
            .cloned()
            .unwrap_or(Value::Null),
        prop(request, "toolConfig")
            .filter(|v| !undefined(v))
            .cloned()
            .unwrap_or(Value::Null),
        prop(request, "generationConfig")
            .filter(|v| !undefined(v))
            .cloned()
            .unwrap_or(Value::Null),
    ];
    let material = js_json_stringify(&Value::Array(vals.into_iter().collect()));
    let mut digest = Sha256::new();
    digest.update(material.as_bytes());
    Ok(Value::String(hex::encode(digest.finalize())))
}

fn prune(now: &Value, entries: &mut Vec<Refusal>) {
    entries.retain(|e| !js_rel(&js_add(&e.blocked_until, STRIKE_WINDOW), now, true));
    while entries.len() > 500 {
        entries.remove(0);
    }
}

// open-sse/services/antigravity429Guard.js:94
pub fn remember_antigravity429_refusal(
    key: Value,
    upstream_hint_ms: Value,
    now: Value,
) -> Result<Value, String> {
    if !truthy(&key) {
        return Ok(Value::Null);
    }
    let now = now_value(&now);
    let id = key_string(&key);
    REFUSALS.with(|cell| {
        let mut entries = cell.borrow_mut();
        let previous = entries.iter().find(|e| e.key == id).cloned();
        let strikes = if let Some(p) = previous {
            if js_rel(&js_add(&p.blocked_until, STRIKE_WINDOW), &now, false) {
                p.strikes + 1.0
            } else {
                1.0
            }
        } else {
            1.0
        };
        let hint = crate::js::as_number(&upstream_hint_ms).unwrap_or(f64::NAN);
        let block_ms = if hint.is_finite() && hint > 0.0 {
            hint.min(MAX_BLOCK)
        } else {
            (BASE * 2.0_f64.powf(strikes - 1.0)).min(MAX_BLOCK)
        };
        entries.retain(|e| e.key != id);
        entries.push(Refusal {
            key: id,
            blocked_until: js_add(&now, block_ms),
            strikes,
        });
        prune(&now, &mut entries);
        Ok(json!({"blockMs": crate::js::number(block_ms), "strikes": crate::js::number(strikes)}))
    })
}

// open-sse/services/antigravity429Guard.js:110
pub fn get_active_antigravity_refusal(key: Value, now: Value) -> Result<Value, String> {
    if !truthy(&key) {
        return Ok(Value::Null);
    }
    let now = now_value(&now);
    let id = key_string(&key);
    REFUSALS.with(|cell| {
        let entries = cell.borrow();
        let Some(entry) = entries.iter().find(|e| e.key == id) else {
            return Ok(Value::Null);
        };
        if js_rel(&entry.blocked_until, &now, false) {
            return Ok(Value::Null);
        }
        Ok(
            json!({"remainingMs": crate::js::number(number(&entry.blocked_until) - number(&now)),
            "strikes": crate::js::number(entry.strikes)}),
        )
    })
}

// open-sse/services/antigravity429Guard.js:118
pub fn build_antigravity_refusal_replay_response(refusal: Value) -> Result<Value, String> {
    if refusal.is_null() || undefined(&refusal) {
        return Err("TypeError: Cannot read properties of null (reading 'remainingMs')".into());
    }
    let remaining = number(prop(&refusal, "remainingMs").unwrap_or(&crate::js::undefined()));
    let seconds = (remaining / 1000.0).ceil().max(1.0);
    let strikes = number(prop(&refusal, "strikes").unwrap_or(&crate::js::undefined()));
    let _message = format!(
        "Antigravity refused this exact request with 429 RESOURCE_EXHAUSTED and {MARKER} for another {}s (repeat {}), to avoid hammering the upstream. If the account still has quota, the upstream is refusing the request content itself (for example a third-party agent identity in the system prompt); change the request or use another provider.",
        crate::js::number_to_string(seconds),
        crate::js::number_to_string(strikes)
    );
    Ok(json!({}))
}

// open-sse/services/antigravity429Guard.js:130
pub fn is_antigravity_refusal_replay(status: Value, error_message: Value) -> Result<Value, String> {
    let status_num = crate::js::as_number(&status);
    Ok(Value::Bool(
        status_num == Some(429.0) && error_message.as_str().is_some_and(|s| s.contains(MARKER)),
    ))
}
