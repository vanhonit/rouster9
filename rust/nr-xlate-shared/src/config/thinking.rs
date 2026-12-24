//! Rust home of the pure thinking helpers of open-sse/translator/concerns/{thinking,thinkingUnified}.js.
//! The original's config↔translator import cycle cannot exist between Rust crates, so the translator unit (C1) reuses this module instead of porting its own copy.
use regex::Regex;
use serde_json::{Value, json};

pub const LEVEL_TO_BUDGET: &[(&str, f64)] = &[
    ("none", 0.0),
    ("minimal", 512.0),
    ("low", 1024.0),
    ("medium", 8192.0),
    ("high", 3.0 * 8192.0),
    ("xhigh", 4.0 * 8192.0),
    ("max", 128000.0),
];
pub fn js_trim(s: &str) -> String {
    crate::config::jsv::js_trim(s)
}
pub fn effort_to_budget(e: &str) -> Option<f64> {
    LEVEL_TO_BUDGET
        .iter()
        .find(|(k, _)| *k == e.to_lowercase())
        .map(|(_, v)| *v)
}

pub fn parse_suffix(model: &Value) -> (Value, Value) {
    let Some(model) = model.as_str() else {
        return (model.clone(), Value::Null);
    };
    let re = Regex::new(r"^([^\n\r\u{2028}\u{2029}]*)\(([^()]+)\)(?:[\u{0009}\u{000b}\u{000c}\u{0020}\u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}])*$").expect("literal regex");
    let Some(c) = re.captures(model) else {
        return (Value::String(model.into()), Value::Null);
    };
    let clean = js_trim(&c[1]);
    let raw = js_trim(&c[2]).to_lowercase();
    let o = if raw == "none" || raw == "off" {
        json!({"mode":"none"})
    } else if raw == "auto" {
        json!({"mode":"auto"})
    } else if raw == "ultra" || raw == "persistent" {
        json!({"mode":"level","level":raw})
    } else if raw.bytes().all(|b| b.is_ascii_digit()) {
        json!({"mode":"budget","budget":crate::config::jsv::js_number(&Value::String(raw))})
    } else if effort_to_budget(&raw).is_some() {
        json!({"mode":"level","level":raw})
    } else {
        Value::Null
    };
    (Value::String(clean), o)
}

pub fn extract_thinking(body: &Value) -> Value {
    if !body.is_object() {
        return Value::Null;
    }
    let output_effort = body
        .get("output_config")
        .and_then(Value::as_object)
        .and_then(|o| o.get("effort"))
        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    let effort = output_effort.or_else(|| {
        body.get("reasoning_effort")
            .filter(|v| !v.is_null() && !crate::js::is_undefined(v))
            .or_else(|| {
                body.get("reasoning")
                    .and_then(Value::as_object)
                    .and_then(|o| o.get("effort"))
            })
    });
    if let Some(e) = effort.and_then(Value::as_str).filter(|x| !x.is_empty()) {
        let e = e.to_lowercase();
        return if e == "none" || e == "off" {
            json!({"mode":"none"})
        } else if e == "auto" {
            json!({"mode":"auto"})
        } else {
            json!({"mode":"level","level":e})
        };
    }
    if let Some(t) = body.get("thinking").and_then(Value::as_object) {
        if t.get("type").and_then(Value::as_str) == Some("disabled") {
            return json!({"mode":"none"});
        }
        if matches!(
            t.get("type").and_then(Value::as_str),
            Some("adaptive") | Some("enabled")
        ) {
            let n = t
                .get("budget_tokens")
                .map(crate::config::jsv::js_number)
                .unwrap_or(f64::NAN);
            if n.is_finite() && n > 0.0 {
                return json!({"mode":"budget","budget":n});
            }
            return json!({"mode":"auto"});
        }
    }
    let tc = body
        .get("thinkingConfig")
        .or_else(|| {
            body.get("generationConfig")
                .and_then(Value::as_object)
                .and_then(|o| o.get("thinkingConfig"))
        })
        .or_else(|| {
            body.get("request")
                .and_then(Value::as_object)
                .and_then(|o| o.get("generationConfig"))
                .and_then(Value::as_object)
                .and_then(|o| o.get("thinkingConfig"))
        });
    if let Some(tc) = tc.and_then(Value::as_object) {
        if let Some(level) = tc.get("thinkingLevel").and_then(Value::as_str) {
            return json!({"mode":"level","level":level.to_lowercase()});
        }
        let n = tc
            .get("thinkingBudget")
            .map(crate::config::jsv::js_number)
            .unwrap_or(f64::NAN);
        if n.is_finite() {
            if n == 0.0 {
                return json!({"mode":"none"});
            }
            if n < 0.0 {
                return json!({"mode":"auto"});
            }
            return json!({"mode":"budget","budget":n});
        }
    }
    if body.get("enable_thinking") == Some(&Value::Bool(false)) {
        return json!({"mode":"none"});
    }
    if body.get("enable_thinking") == Some(&Value::Bool(true)) {
        let n = body
            .get("thinking_budget")
            .map(crate::config::jsv::js_number)
            .unwrap_or(f64::NAN);
        if n.is_finite() && n > 0.0 {
            return json!({"mode":"budget","budget":n});
        }
        return json!({"mode":"auto"});
    }
    Value::Null
}
