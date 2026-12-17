//! Ports of `open-sse/utils/usageTracking.js` and `requestDetail.js` usage mapping.
use serde_json::{Value, json};

fn prop(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

fn zero(value: Value) -> Value {
    if nr_jsw::is_undefined(&value) || value.is_null() {
        json!(0)
    } else {
        value
    }
}

fn coalesce(first: Value, second: Value) -> Value {
    if nr_jsw::is_undefined(&first) || first.is_null() {
        second
    } else {
        first
    }
}

fn add_numbers(left: &Value, right: &Value) -> Value {
    json!(left.as_i64().unwrap_or(0) + right.as_i64().unwrap_or(0))
}

#[allow(dead_code)]
fn number_or_undefined(value: Value) -> Value {
    if nr_jsw::is_undefined(&value) || value.is_null() {
        return nr_jsw::undefined();
    }
    let number = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
        _ => None,
    };
    match number.filter(|n| n.is_finite()) {
        Some(n) if n.fract() == 0.0 => json!(n as i64),
        Some(n) => serde_json::Number::from_f64(n).map_or_else(nr_jsw::undefined, Value::Number),
        None => nr_jsw::undefined(),
    }
}

/// `extractUsageFromResponse` (`open-sse/handlers/chatCore/requestDetail.js:24-42`).
/// The JS object literal keeps these properties even when their values are undefined.
pub fn usage_tokens_from_response(response: &Value) -> Value {
    if !response.is_object() {
        return Value::Null;
    }
    let usage = response.get("usage").cloned().unwrap_or_else(|| json!({}));
    // requestDetail.js:33-42, Claude and Responses API.
    if !nr_jsw::is_undefined(&prop(&usage, "input_tokens")) {
        return json!({
            "prompt_tokens": zero(prop(&usage, "input_tokens")),
            "completion_tokens": zero(prop(&usage, "output_tokens")),
            "cached_tokens": coalesce(prop(&usage, "cached_tokens"), prop(&prop(&usage, "input_tokens_details"), "cached_tokens")),
            "cache_read_input_tokens": prop(&usage, "cache_read_input_tokens"),
            "cache_creation_input_tokens": prop(&usage, "cache_creation_input_tokens"),
            "cache_creation_1h_input_tokens": prop(&prop(&usage, "cache_creation"), "ephemeral_1h_input_tokens"),
        });
    }
    // requestDetail.js:45-52, OpenAI Chat Completions.
    if !nr_jsw::is_undefined(&prop(&usage, "prompt_tokens")) {
        return json!({
            "prompt_tokens": zero(prop(&usage, "prompt_tokens")),
            "completion_tokens": zero(prop(&usage, "completion_tokens")),
            "cached_tokens": coalesce(prop(&usage, "cached_tokens"), prop(&prop(&usage, "prompt_tokens_details"), "cached_tokens")),
            "reasoning_tokens": prop(&prop(&usage, "completion_tokens_details"), "reasoning_tokens"),
        });
    }
    let usage_metadata = response.get("usageMetadata").cloned().or_else(|| {
        response
            .get("response")
            .and_then(|v| v.get("usageMetadata"))
            .cloned()
    });
    if let Some(meta) = usage_metadata {
        return json!({
            "prompt_tokens": zero(prop(&meta, "promptTokenCount")),
            "completion_tokens": zero(prop(&meta, "candidatesTokenCount")),
            "cached_tokens": zero(prop(&meta, "cachedContentTokenCount")),
            "reasoning_tokens": zero(prop(&meta, "thoughtsTokenCount")),
        });
    }
    if response.get("done") == Some(&Value::Bool(true))
        && (response.get("prompt_eval_count").is_some() || response.get("eval_count").is_some())
    {
        let prompt = zero(prop(response, "prompt_eval_count"));
        let completion = zero(prop(response, "eval_count"));
        return json!({"prompt_tokens":prompt.clone(),"completion_tokens":completion.clone(),"total_tokens":add_numbers(&prompt, &completion),"cached_tokens":zero(prop(response, "prompt_eval_cached_count"))});
    }
    Value::Null
}

/// `addBufferToUsage` (`open-sse/utils/usageTracking.js:33-56`).
pub fn add_buffer_to_usage(usage: &Value) -> Value {
    let mut result = usage.clone();
    if let Some(object) = result.as_object_mut() {
        if let Some(value) = object.get("prompt_tokens").and_then(Value::as_f64) {
            let updated = value + 2000.0;
            object.insert(
                "prompt_tokens".into(),
                if updated.fract() == 0.0 {
                    json!(updated as i64)
                } else {
                    json!(updated)
                },
            ); // usageTracking.js:21,45
        }
        if let Some(value) = object.get("total_tokens").and_then(Value::as_f64) {
            let updated = value + 2000.0;
            object.insert(
                "total_tokens".into(),
                if updated.fract() == 0.0 {
                    json!(updated as i64)
                } else {
                    json!(updated)
                },
            ); // usageTracking.js:49
        } else if let (Some(prompt), Some(completion)) = (
            object.get("prompt_tokens").and_then(Value::as_f64),
            object.get("completion_tokens").and_then(Value::as_f64),
        ) {
            let updated = prompt + completion;
            object.insert(
                "total_tokens".into(),
                if updated.fract() == 0.0 {
                    json!(updated as i64)
                } else {
                    json!(updated)
                },
            ); // usageTracking.js:51-53
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_preserves_undefined_cache_keys_and_order() {
        let value =
            usage_tokens_from_response(&json!({"usage":{"input_tokens":1,"output_tokens":2}}));
        let keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            [
                "prompt_tokens",
                "completion_tokens",
                "cached_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
                "cache_creation_1h_input_tokens"
            ]
        );
        assert!(nr_jsw::is_undefined(&value["cached_tokens"]));
    }

    #[test]
    fn usage_maps_cache_creation_fallback() {
        let value = usage_tokens_from_response(
            &json!({"usage":{"input_tokens":1,"output_tokens":2,"cache_creation":{"ephemeral_1h_input_tokens":3}}}),
        );
        assert_eq!(value["cache_creation_1h_input_tokens"], json!(3));
    }

    #[test]
    fn buffer_adds_prompt_and_total() {
        assert_eq!(
            add_buffer_to_usage(&json!({"prompt_tokens":1,"completion_tokens":2}))["total_tokens"],
            json!(2003)
        );
    }
}
