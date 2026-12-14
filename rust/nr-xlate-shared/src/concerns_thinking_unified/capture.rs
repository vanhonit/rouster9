use serde_json::{Value, json};

// file.js:109-125
pub fn capture_thinking(body: Value) -> Result<Value, String> {
    let cfg = crate::concerns_thinking_unified::extract_thinking(body.clone())?;
    if cfg.is_null() || cfg.get("mode") == Some(&Value::String("none".into())) {
        return Ok(cfg);
    }
    let Some(object) = body.as_object() else {
        return Ok(cfg);
    };
    let display = object
        .get("reasoning")
        .and_then(|v| v.get("summary"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && *s != "none")
        .map(|_| "summarized")
        .or_else(|| {
            object
                .get("reasoning_effort")
                .and_then(Value::as_str)
                .map(|_| "summarized")
        });
    Ok(match display {
        Some(d) => {
            let mut o = cfg.as_object().cloned().unwrap_or_default();
            o.insert("display".into(), json!(d));
            Value::Object(o)
        }
        None => cfg,
    })
}
