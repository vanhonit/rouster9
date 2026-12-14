//! Port of `open-sse/providers/pricing.js`.
#![forbid(unsafe_code)]

mod data;
use serde_json::{Map, Value};
use std::sync::OnceLock;

fn tables() -> Value {
    // Parsed once: the source holds the tables as module constants.
    static TABLES: OnceLock<Value> = OnceLock::new();
    TABLES
        .get_or_init(|| {
            // INFALLIBLE: data::TABLES is this crate's own literal copy of the source's tables;
            // a malformed text would fail every recorded case of every function, not one input.
            serde_json::from_str(data::TABLES).expect("pricing tables literal parses")
        })
        .clone()
}
fn table(name: &str) -> Value {
    tables().get(name).cloned().unwrap_or(Value::Null)
}
fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}
fn glob(pattern: &str, model: &str) -> bool {
    fn walk(p: &[u8], m: &[u8]) -> bool {
        if p.is_empty() {
            return m.is_empty();
        }
        if p[0] == b'*' {
            return walk(&p[1..], m) || (!m.is_empty() && walk(p, &m[1..]));
        }
        !m.is_empty() && p[0].eq_ignore_ascii_case(&m[0]) && walk(&p[1..], &m[1..])
    }
    walk(pattern.as_bytes(), model.as_bytes())
}
fn pricing_obj(v: &Value) -> Option<Value> {
    v.as_object().map(|_| v.clone())
}

/// Source lines 22-26.
pub fn is_free_model(model: Value) -> Result<Value, String> {
    if !js_truthy(&model) {
        return Ok(Value::Bool(false));
    }
    let lower = js_string(&model).to_ascii_lowercase();
    let free = table("FREE_MODEL_NAMESPACES").as_array().is_some_and(|a| {
        a.iter()
            .any(|x| lower.starts_with(&js_string(x).to_ascii_lowercase()))
    });
    Ok(Value::Bool(free))
}

/// Source lines 421-424.
pub fn match_pattern(pattern: Value, model: Value) -> Result<Value, String> {
    let Some(p) = pattern.as_str() else {
        return Err("TypeError: pattern.split is not a function".into());
    };
    let m = js_string(&model);
    Ok(Value::Bool(glob(p, &m)))
}

/// Source lines 437-460.
pub fn get_pricing_for_model(provider: String, model: String) -> Result<Option<Value>, String> {
    if model.is_empty() {
        return Ok(None);
    }
    let all = tables();
    if let Some(v) = all
        .get("PROVIDER_PRICING")
        .and_then(|x| x.get(&provider))
        .and_then(|x| x.get(&model))
        .filter(|_| !provider.is_empty())
    {
        return Ok(pricing_obj(v));
    }
    if is_free_model(Value::String(model.clone()))? == Value::Bool(true) {
        return Ok(pricing_obj(&all["ZERO_PRICING"]));
    }
    let base = model.rsplit('/').next().unwrap_or(&model);
    if let Some(v) = all
        .get("MODEL_PRICING")
        .and_then(|x| x.get(base))
        .or_else(|| all.get("MODEL_PRICING").and_then(|x| x.get(&model)))
    {
        return Ok(pricing_obj(v));
    }
    if let Some(items) = all.get("PATTERN_PRICING").and_then(Value::as_array) {
        for item in items {
            let pat = item.get("pattern").and_then(Value::as_str).unwrap_or("");
            if glob(pat, base) || glob(pat, &model) {
                return Ok(pricing_obj(item.get("pricing").unwrap_or(&Value::Null)));
            }
        }
    }
    Ok(None)
}

/// Source lines 467-469.
pub fn get_default_pricing() -> Result<Value, String> {
    Ok(tables()
        .get("PROVIDER_PRICING")
        .cloned()
        .unwrap_or(Value::Null))
}

/// Source lines 476-479.
pub fn format_cost(cost: f64) -> Result<String, String> {
    if cost.is_nan() {
        return Ok("$0.00".into());
    }
    if cost.is_infinite() {
        return Ok(format!("${}", crate::js::number_to_string(cost)));
    }
    if cost.abs() >= 1e21 {
        return Ok(format!("${}", js_number_string(cost)));
    }
    Ok(format!("${:.2}", if cost == 0.0 { 0.0 } else { cost }))
}
fn js_number_string(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        }
    } else {
        let text = format!("{n:e}");
        if text.contains('e') && !text.contains("e-") {
            text.replace('e', "e+")
        } else {
            text
        }
    }
}

fn to_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                0.0
            } else if s == "Infinity" {
                f64::INFINITY
            } else if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                i64::from_str_radix(hex, 16).map_or(f64::NAN, |n| n as f64)
            } else {
                s.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Value::Array(a) => {
            let text = a
                .iter()
                .map(|x| {
                    if x.is_null() {
                        String::new()
                    } else {
                        js_string(x)
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            to_number(&Value::String(text))
        }
        Value::Object(_) => f64::NAN,
    }
}
fn rate_num(obj: &Map<String, Value>, key: &str) -> f64 {
    obj.get(key).map_or(f64::NAN, to_number)
}
fn token_num(obj: &Map<String, Value>, key: &str) -> f64 {
    obj.get(key).filter(|v| js_truthy(v)).map_or(0.0, to_number)
}

/// Source lines 487-529.
pub fn calculate_cost_from_tokens(tokens: Value, pricing: Value) -> Result<f64, String> {
    if !js_truthy(&tokens) || !js_truthy(&pricing) {
        return Ok(0.0);
    }
    let empty = Map::new();
    let t = tokens.as_object().unwrap_or(&empty);
    let p = pricing.as_object().unwrap_or(&empty);
    let input = if js_truthy(t.get("prompt_tokens").unwrap_or(&Value::Null)) {
        token_num(t, "prompt_tokens")
    } else {
        token_num(t, "input_tokens")
    };
    let cached = if js_truthy(t.get("cached_tokens").unwrap_or(&Value::Null)) {
        token_num(t, "cached_tokens")
    } else {
        token_num(t, "cache_read_input_tokens")
    };
    let creation = token_num(t, "cache_creation_input_tokens");
    let mut rates = p;
    let mut merged = Map::new();
    if let Some(lc) = p.get("long_context").and_then(Value::as_object) {
        if input <= rate_num(lc, "threshold") {
            // Keep the base pricing below the long-context threshold.
        } else {
            merged.extend(p.clone());
            merged.extend(lc.clone());
            rates = &merged;
        }
    }
    let mut cost =
        (0.0_f64).max(input - cached - creation) * (rate_num(rates, "input") / 1000000.0);
    if cached > 0.0 {
        cost += cached
            * ((if js_truthy(rates.get("cached").unwrap_or(&Value::Null)) {
                rate_num(rates, "cached")
            } else {
                rate_num(rates, "input")
            }) / 1000000.0);
    }
    cost += (if js_truthy(t.get("completion_tokens").unwrap_or(&Value::Null)) {
        token_num(t, "completion_tokens")
    } else {
        token_num(t, "output_tokens")
    }) * (rate_num(rates, "output") / 1000000.0);
    let reasoning = token_num(t, "reasoning_tokens");
    if reasoning > 0.0 {
        cost += reasoning
            * ((if js_truthy(rates.get("reasoning").unwrap_or(&Value::Null)) {
                rate_num(rates, "reasoning")
            } else {
                rate_num(rates, "output")
            }) / 1000000.0);
    }
    if creation > 0.0 {
        let one = creation.min(token_num(t, "cache_creation_1h_input_tokens"));
        cost += (creation - one)
            * ((if js_truthy(rates.get("cache_creation").unwrap_or(&Value::Null)) {
                rate_num(rates, "cache_creation")
            } else {
                rate_num(rates, "input")
            }) / 1000000.0);
        cost += one
            * ((if js_truthy(rates.get("cache_creation_1h").unwrap_or(&Value::Null)) {
                rate_num(rates, "cache_creation_1h")
            } else {
                rate_num(rates, "input") * 2.0
            }) / 1000000.0);
    }
    Ok(cost)
}
