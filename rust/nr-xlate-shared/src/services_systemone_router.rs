//! Port of `open-sse/services/systemoneRouter.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Map, Value};
use std::cell::RefCell;

const MAX_STATE_CHARS: f64 = 2000.0;
const STICKY_SESSION_TTL_MS: f64 = 2.0 * 60.0 * 60.0 * 1000.0;

#[derive(Clone)]
struct StickyEntry {
    combo: String,
    session: String,
    model: String,
    last_used: f64,
}

thread_local! {
    static STICKY: RefCell<Vec<StickyEntry>> = const { RefCell::new(Vec::new()) };
}

fn undefined(v: &Value) -> bool {
    crate::js::is_undefined(v)
}

fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn array(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}

fn js_slice(s: &str, max: &Value) -> Value {
    let n = if undefined(max) {
        MAX_STATE_CHARS
    } else {
        nr_jsw::to_number(max)
    };
    let len = s.encode_utf16().count() as f64;
    // `String.prototype.slice(0, end)` (ES2023 22.1.3.18): ToIntegerOrInfinity (NaN is 0, a
    // fraction truncates), a negative end counts from the end and clamps at 0, a large end is
    // the length.
    let end = if n.is_nan() || n == f64::NEG_INFINITY {
        0.0
    } else if n < 0.0 {
        (len + n.trunc()).max(0.0)
    } else if n.is_infinite() {
        len
    } else {
        n.trunc().min(len)
    };
    crate::js::utf16_string(crate::utf16::slice_units(
        &s.encode_utf16().collect::<Vec<_>>(),
        0,
        end as usize,
    ))
}

fn extract_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    let Some(parts) = content.as_array() else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| {
            if let Some(s) = part.as_str() {
                return Some(s.to_owned());
            }
            if prop(part, "type").as_str() == Some("text") {
                return prop(part, "text").as_str().map(ToOwned::to_owned);
            }
            None
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn trimmed_slice(text: &str, max: &Value) -> Value {
    js_slice(&nr_jsw::js_trim(text), max)
}

/// file.js:27-61
pub fn extract_prompt_state(body: Value, max_chars: Value) -> Result<Value, String> {
    if !truthy(&body) || (!body.is_object() && !body.is_array()) || undefined(&body) {
        return Ok(Value::String(String::new()));
    }
    let messages = match prop(&body, "messages") {
        Value::Array(a) => Some(a),
        _ => match prop(&body, "input") {
            Value::Array(a) => Some(a),
            _ => None,
        },
    };
    if let Some(items) = messages.filter(|x| !x.is_empty()) {
        for msg in items.iter().rev() {
            let role = prop(msg, "role");
            let typ = prop(msg, "type");
            let content = prop(msg, "content");
            let text_value = if !undefined(&content) && !content.is_null() {
                content.clone()
            } else {
                prop(msg, "text")
            };
            if role.as_str() == Some("user")
                || typ.as_str() == Some("message")
                || (!truthy(&role) && truthy(&content))
            {
                let text = extract_text(&text_value);
                if !text.trim().is_empty() {
                    return Ok(trimmed_slice(&text, &max_chars));
                }
            }
        }
        if let Some(last) = items.last() {
            let content = prop(last, "content");
            let text_value = if !undefined(&content) && !content.is_null() {
                content
            } else {
                prop(last, "text")
            };
            let text = extract_text(&text_value);
            if !text.is_empty() {
                return Ok(trimmed_slice(&text, &max_chars));
            }
        }
    }
    let prompt = prop(&body, "prompt");
    match prompt.as_str() {
        Some(s) if !s.trim().is_empty() => return Ok(trimmed_slice(s, &max_chars)),
        _ => {}
    }
    let input = prop(&body, "input");
    match input.as_str() {
        Some(s) if !s.trim().is_empty() => return Ok(trimmed_slice(s, &max_chars)),
        _ => {}
    }
    Ok(Value::String(String::new()))
}

/// file.js:86-95
pub fn build_choice_criteria(models: Value) -> Result<Value, String> {
    let mut criteria = Map::new();
    let Some(items) = array(&models) else {
        return Ok(Value::Object(criteria));
    };
    for model in items {
        if let Some(s) = model.as_str() {
            let trimmed = nr_jsw::js_trim(s);
            if !trimmed.is_empty() {
                criteria.insert(trimmed.to_owned(), Value::Null);
            }
        }
    }
    Ok(Value::Object(criteria))
}

/// file.js:103-131
pub fn parse_system_one_route_answer(json: Value) -> Result<Value, String> {
    if !json.is_object() || json.is_null() || undefined(&json) {
        return Ok(Value::Null);
    }
    let route = prop(&prop(&json, "answers"), "route");
    if !route.is_object() || route.is_null() || undefined(&route) {
        return Ok(Value::Null);
    }
    let choice = prop(&route, "choice");
    let choice = choice.as_str().map(str::trim).unwrap_or("");
    if choice.is_empty() {
        return Ok(Value::Null);
    }
    let confidence = prop(&route, "confidence");
    let confidence = if confidence.is_number() && confidence.as_f64().is_some_and(f64::is_finite) {
        confidence
    } else {
        Value::Null
    };
    let raw_probabilities = prop(&route, "probabilities");
    let probabilities = if raw_probabilities.is_object() && !raw_probabilities.is_array() {
        let mut out = Map::new();
        if let Some(entries) = raw_probabilities.as_object() {
            for (key, value) in entries {
                let num = if value.is_number() {
                    value.as_f64().unwrap_or(f64::NAN)
                } else {
                    nr_jsw::to_number(value)
                };
                if num.is_finite() {
                    out.insert(key.clone(), crate::js::number(num));
                }
            }
        }
        Value::Object(out)
    } else {
        Value::Null
    };
    Ok(
        serde_json::json!({"choice": choice, "confidence": confidence, "probabilities": probabilities}),
    )
}

fn number_for(v: &Value) -> f64 {
    if undefined(v) || v.is_null() {
        0.0
    } else {
        nr_jsw::to_number(v)
    }
}

/// file.js:144-160
pub fn order_models_by_choice(models: Value, choice_result: Value) -> Result<Value, String> {
    let Some(items) = array(&models) else {
        return Ok(if truthy(&models) {
            models
        } else {
            Value::Array(Vec::new())
        });
    };
    if items.len() <= 1 {
        return Ok(models);
    }
    let choice = prop(&choice_result, "choice");
    let Some(choice_s) = choice.as_str() else {
        return Ok(Value::Array(items.clone()));
    };
    if !items.iter().any(|x| x.as_str() == Some(choice_s)) {
        return Ok(Value::Array(items.clone()));
    }
    let probabilities = prop(&choice_result, "probabilities");
    let mut others: Vec<Value> = items
        .iter()
        .filter(|x| x.as_str() != Some(choice_s))
        .cloned()
        .collect();
    if probabilities.is_object() {
        others.sort_by(|a, b| {
            let pa = number_for(&prop(&probabilities, a.as_str().unwrap_or("")));
            let pb = number_for(&prop(&probabilities, b.as_str().unwrap_or("")));
            pb.partial_cmp(&pa).unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    let mut result = vec![Value::String(choice_s.to_owned())];
    result.extend(others);
    Ok(Value::Array(result))
}

/// file.js:170-191
pub fn get_sticky_combo_model(
    combo_name: Value,
    session_id: Value,
    models: Value,
) -> Result<Value, String> {
    if !truthy(&session_id) || !truthy(&combo_name) || array(&models).is_none() {
        return Ok(Value::Null);
    }
    let combo = nr_jsw::to_string(&combo_name);
    let session = nr_jsw::to_string(&session_id);
    let now = pinned::now_ms();
    let found = STICKY.with(|store| {
        let mut store = store.borrow_mut();
        let pos = store
            .iter()
            .position(|x| x.combo == combo && x.session == session)?;
        if now - store[pos].last_used > STICKY_SESSION_TTL_MS {
            store.remove(pos);
            return None;
        }
        let model = store[pos].model.clone();
        let valid = array(&models).is_some_and(|xs| xs.iter().any(|x| x.as_str() == Some(&model)));
        if !valid {
            store.remove(pos);
            return None;
        }
        store[pos].last_used = pinned::now_ms();
        Some(model)
    });
    Ok(found.map_or(Value::Null, Value::String))
}
