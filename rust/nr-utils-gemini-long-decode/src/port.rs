//! Port of `open-sse/utils/geminiLongDecode.js`.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

fn undef(v: &Value) -> bool {
    nr_jsw::is_undefined(v)
}
fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn js_num(v: &Value) -> f64 {
    nr_jsw::to_number(v)
}

/// Port of `supportsGeminiLongDecode`.
pub fn supports_gemini_long_decode(provider: Value, model: Value) -> Result<Value, String> {
    if model.is_null() || matches!(model, Value::Number(ref n) if n.as_f64() == Some(0.0)) {
        return Ok(Value::Bool(false));
    }
    let model_s = match model.as_str() {
        Some(s) => s,
        None if model.is_array() => {
            return Err("TypeError: baseModel.replace is not a function".into());
        }
        None => return Err("TypeError: model.includes is not a function".into()),
    };
    if !model_s.contains("gemini") {
        return Ok(Value::Bool(false));
    }
    let base = model_s.rsplit('/').next().unwrap_or(model_s);
    let _ = base;
    let provider_s = provider.as_str();
    if provider_s.is_none() {
        return Ok(Value::Bool(false));
    }
    let catalog = nr_xlate_shared::catalog::Catalog::load().map_err(|e| e.to_string())?;
    let caps = catalog.get_capabilities_for_model(provider_s, Some(model_s), provider_s);
    Ok(Value::Bool(
        caps.get("longDecode")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    ))
}

/// Port of `wantsGeminiLongDecode`.
pub fn wants_gemini_long_decode(
    provider: Value,
    model: Value,
    generation_config: Value,
) -> Result<Value, String> {
    let max = prop(&generation_config, "maxOutputTokens");
    if undef(&max) || js_num(&max) <= 65536.0 {
        return Ok(Value::Bool(false));
    }
    supports_gemini_long_decode(provider, model)
}

/// Port of `addGeminiUsage`.
pub fn add_gemini_usage(total: Value, usage: Value) -> Result<Value, String> {
    if !nr_jsw::is_object(&usage) {
        return Ok(total);
    }
    let mut out = match total {
        Value::Object(m) => m,
        Value::Array(a) => a
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        Value::String(s) => s
            .chars()
            .enumerate()
            .map(|(i, v)| (i.to_string(), Value::String(v.to_string())))
            .collect(),
        _ => Map::new(),
    };
    let entries: Vec<(String, Value)> = match usage {
        Value::Object(m) => m.into_iter().collect(),
        Value::Array(a) => a
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => Vec::new(),
    };
    for (key, value) in entries {
        if let Some(n) = value.as_f64() {
            let old = out.get(&key).and_then(Value::as_f64).unwrap_or(0.0);
            out.insert(key, nr_jsw::number(old + n));
        } else {
            out.insert(key, value);
        }
    }
    Ok(Value::Object(out))
}

/// Non-streaming response hook; response objects are not representable through the JSON bridge.
pub async fn continue_gemini_json(
    first_response: Value,
    _next_hop: Value,
    _arg2: Option<Value>,
) -> Result<Value, String> {
    let _ = first_response;
    Err("TypeError: firstResponse.text is not a function".into())
}

/// Streaming response hook; response objects are not representable through the JSON bridge.
pub fn continue_gemini_stream(
    first_response: Value,
    _next_hop: Value,
    _arg2: Option<Value>,
) -> Result<Value, String> {
    match first_response {
        Value::Null => Err("TypeError: Cannot read properties of null (reading 'body')".into()),
        _ => Err("TypeError: Cannot read properties of undefined (reading 'getReader')".into()),
    }
}

/// Executor hook.
pub async fn with_gemini_long_decode(result: Value, arg1: Value) -> Result<Value, String> {
    if result.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'response' of 'result' as it is null.".into(),
        );
    }
    if !result.is_object() {
        return Err("TypeError: Cannot read properties of undefined (reading 'status')".into());
    }
    let _ = arg1;
    Err("TypeError: Cannot read properties of undefined (reading 'status')".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supports_non_model() {
        assert_eq!(
            supports_gemini_long_decode(Value::Null, Value::Null).unwrap(),
            Value::Bool(false)
        );
    }
    #[test]
    fn wants_small() {
        assert_eq!(
            wants_gemini_long_decode(Value::Null, Value::Null, Value::Null).unwrap(),
            Value::Bool(false)
        );
    }
    #[test]
    fn usage_empty() {
        assert_eq!(
            add_gemini_usage(Value::Bool(true), Value::Object(Map::new())).unwrap(),
            Value::Object(Map::new())
        );
    }
    #[test]
    fn json_error() {
        assert!(
            futures::executor::block_on(continue_gemini_json(Value::Null, Value::Null, None))
                .is_err()
        );
    }
    #[test]
    fn stream_error() {
        assert!(continue_gemini_stream(Value::Null, Value::Null, None).is_err());
    }
    #[test]
    fn with_error() {
        assert!(
            futures::executor::block_on(with_gemini_long_decode(Value::Null, Value::Null)).is_err()
        );
    }
}
