use serde_json::{Value, json};

fn string_mode(value: &Value) -> Option<Value> {
    let s = value.as_str()?.to_lowercase();
    Some(if s == "none" || s == "off" {
        json!({"mode":"none"})
    } else if s == "auto" {
        json!({"mode":"auto"})
    } else {
        json!({"mode":"level", "level": s})
    })
}

// file.js:50-103
pub fn extract_thinking(body: Value) -> Result<Value, String> {
    let Some(object) = body.as_object() else {
        return Ok(Value::Null);
    };
    #[expect(
        clippy::collapsible_if,
        reason = "preserve source statement boundaries"
    )]
    if let Some(value) = object.get("output_config").and_then(|v| v.get("effort")) {
        if value.as_str().is_some_and(|s| !s.is_empty()) {
            return Ok(string_mode(value).unwrap_or(Value::Null));
        }
    }
    let effort = object
        .get("reasoning_effort")
        .or_else(|| object.get("reasoning").and_then(|v| v.get("effort")));
    #[expect(
        clippy::collapsible_if,
        reason = "preserve source statement boundaries"
    )]
    if let Some(value) = effort {
        if value.as_str().is_some_and(|s| !s.is_empty()) {
            return Ok(string_mode(value).unwrap_or(Value::Null));
        }
    }
    if let Some(thinking) = object.get("thinking").and_then(Value::as_object) {
        match thinking.get("type").and_then(Value::as_str) {
            Some("disabled") => return Ok(json!({"mode":"none"})),
            Some("adaptive") | Some("enabled") => {
                #[expect(
                    clippy::collapsible_if,
                    reason = "preserve source statement boundaries"
                )]
                if let Some(n) = thinking.get("budget_tokens").and_then(Value::as_f64) {
                    if n.is_finite() && n > 0.0 {
                        return Ok(json!({"mode":"budget", "budget": crate::js::number(n)}));
                    }
                }
                return Ok(json!({"mode":"auto"}));
            }
            _ => {}
        }
    }
    let tc = object
        .get("thinkingConfig")
        .or_else(|| {
            object
                .get("generationConfig")
                .and_then(|v| v.get("thinkingConfig"))
        })
        .or_else(|| {
            object
                .get("request")
                .and_then(|v| v.get("generationConfig"))
                .and_then(|v| v.get("thinkingConfig"))
        });
    if let Some(tc) = tc.and_then(Value::as_object) {
        if let Some(level) = tc.get("thinkingLevel").and_then(Value::as_str) {
            return Ok(json!({"mode":"level", "level":level.to_lowercase()}));
        }
        if let Some(n) = tc.get("thinkingBudget").and_then(Value::as_f64) {
            return Ok(if n == 0.0 {
                json!({"mode":"none"})
            } else if n < 0.0 {
                json!({"mode":"auto"})
            } else {
                json!({"mode":"budget", "budget":crate::js::number(n)})
            });
        }
    }
    if object.get("enable_thinking") == Some(&Value::Bool(false)) {
        return Ok(json!({"mode":"none"}));
    }
    if object.get("enable_thinking") == Some(&Value::Bool(true)) {
        return Ok(json!({"mode":"auto"}));
    }
    Ok(Value::Null)
}
