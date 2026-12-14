//! The Rust port of `open-sse/translator/concerns/usage.js`.
#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

fn prop(v: &Value, key: &str) -> Value {
    v.as_object()
        .and_then(|o| o.get(key).cloned())
        .unwrap_or_else(crate::js::undefined)
}

fn n(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn number(v: f64) -> Value {
    crate::js::number(v)
}

fn build_from_values(
    prompt: Value,
    completion: Value,
    total: Value,
    cached: Value,
    cache_creation: Value,
    reasoning: Value,
) -> Value {
    let cached_n = n(&cached);
    let creation_n = n(&cache_creation);
    let reasoning_n = n(&reasoning);
    let mut out = Map::new();
    out.insert("prompt_tokens".into(), prompt);
    out.insert("completion_tokens".into(), completion);
    out.insert("total_tokens".into(), total);
    if cached_n > 0.0 || creation_n > 0.0 {
        let mut details = Map::new();
        if cached_n > 0.0 {
            details.insert("cached_tokens".into(), cached);
        }
        if creation_n > 0.0 {
            details.insert("cache_creation_tokens".into(), cache_creation);
        }
        out.insert("prompt_tokens_details".into(), Value::Object(details));
    }
    if reasoning_n > 0.0 {
        out.insert(
            "completion_tokens_details".into(),
            json!({"reasoning_tokens": reasoning}),
        );
    }
    Value::Object(out)
}

// file.js:3-13
/// Port of `buildUsage`.
pub fn build_usage(arg0: serde_json::Value) -> Result<serde_json::Value, String> {
    if arg0.is_null() || crate::js::is_undefined(&arg0) {
        return Err(
            "TypeError: Cannot destructure property 'promptTokens' of 'object null' as it is null."
                .into(),
        );
    }
    Ok(build_from_values(
        prop(&arg0, "promptTokens"),
        prop(&arg0, "completionTokens"),
        prop(&arg0, "totalTokens"),
        prop(&arg0, "cachedTokens").clone_or_zero(),
        prop(&arg0, "cacheCreationTokens").clone_or_zero(),
        prop(&arg0, "reasoningTokens").clone_or_zero(),
    ))
}

trait CloneOrZero {
    fn clone_or_zero(self) -> Value;
}
impl CloneOrZero for Value {
    fn clone_or_zero(self) -> Value {
        if crate::js::is_undefined(&self) {
            number(0.0)
        } else {
            self
        }
    }
}

fn usage_args(raw: &Value, kind: &str) -> Option<(Value, Value, Value, Value, Value, Value)> {
    let z = || number(0.0);
    match kind {
        "claude" => {
            let input = n(&prop(raw, "input_tokens"));
            let read = n(&prop(raw, "cache_read_input_tokens"));
            let create = n(&prop(raw, "cache_creation_input_tokens"));
            let prompt = input + read + create;
            Some((
                number(prompt),
                number(n(&prop(raw, "output_tokens"))),
                number(prompt + n(&prop(raw, "output_tokens"))),
                number(read),
                number(create),
                z(),
            ))
        }
        "gemini" => {
            let cached = n(&prop(raw, "cachedContentTokenCount"));
            let prompt = n(&prop(raw, "promptTokenCount"));
            let thoughts = n(&prop(raw, "thoughtsTokenCount"));
            let total = n(&prop(raw, "totalTokenCount"));
            let mut candidates = n(&prop(raw, "candidatesTokenCount"));
            if candidates == 0.0 && total > 0.0 {
                candidates = (total - prompt - thoughts).max(0.0);
            }
            Some((
                number(prompt),
                number(candidates + thoughts),
                number(total),
                number(cached),
                z(),
                number(thoughts),
            ))
        }
        "kiro" => {
            let input = n(&prop(raw, "inputTokens"));
            let output = n(&prop(raw, "outputTokens"));
            let cached = n(&prop(raw, "cache_read_input_tokens"));
            let cached = if cached != 0.0 {
                cached
            } else {
                n(&prop(raw, "cachedTokens"))
            };
            let cached = if cached != 0.0 {
                cached
            } else {
                n(&prop(raw, "cached_tokens"))
            };
            let creation = n(&prop(raw, "cache_creation_input_tokens"));
            Some((
                number(input),
                number(output),
                number(input + output),
                number(cached),
                number(creation),
                z(),
            ))
        }
        "ollama" => {
            let input = n(&prop(raw, "prompt_eval_count"));
            let output = n(&prop(raw, "eval_count"));
            Some((
                number(input),
                number(output),
                number(input + output),
                number(n(&prop(raw, "prompt_eval_cached_count"))),
                z(),
                z(),
            ))
        }
        "commandcode" => {
            let input = n(&prop(raw, "inputTokens"));
            let output = n(&prop(raw, "outputTokens"));
            let total = if prop(raw, "totalTokens").as_f64().is_some() {
                n(&prop(raw, "totalTokens"))
            } else {
                input + output
            };
            let details = prop(raw, "inputTokenDetails");
            Some((
                number(input),
                number(output),
                number(total),
                number(n(&prop(&details, "cacheReadTokens"))),
                number(n(&prop(&details, "cacheWriteTokens"))),
                z(),
            ))
        }
        // Plain object lookup also sees Object.prototype members.
        "constructor" => Some((
            prop(raw, "promptTokens"),
            prop(raw, "completionTokens"),
            prop(raw, "totalTokens"),
            number(0.0),
            number(0.0),
            number(0.0),
        )),
        "toString"
        | "valueOf"
        | "hasOwnProperty"
        | "__proto__"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toLocaleString" => Some((
            crate::js::undefined(),
            crate::js::undefined(),
            crate::js::undefined(),
            number(0.0),
            number(0.0),
            number(0.0),
        )),
        _ => None,
    }
}

// file.js:71-75
/// Port of `toOpenAIUsage`.
pub fn to_open_ai_usage(
    raw: serde_json::Value,
    kind: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let Some(kind) = kind.as_str() else {
        return Ok(Value::Null);
    };
    if !nr_jsw::is_object(&raw) || crate::js::is_undefined(&raw) {
        return Ok(Value::Null);
    }
    let Some((p, c, t, cached, creation, reasoning)) = usage_args(&raw, kind) else {
        return Ok(Value::Null);
    };
    Ok(build_from_values(p, c, t, cached, creation, reasoning))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn build_details() {
        let v = build_usage(
            json!({"promptTokens": 2, "completionTokens": 3, "totalTokens": 5, "cachedTokens": 1}),
        )
        .expect("ok");
        assert_eq!(v["prompt_tokens_details"]["cached_tokens"], json!(1));
    }
    #[test]
    fn build_missing_is_undefined() {
        let v = build_usage(json!({})).expect("ok");
        assert!(crate::js::is_undefined(&v["prompt_tokens"]));
    }
    #[test]
    fn prototype_to_string() {
        let v = to_open_ai_usage(json!({}), json!("toString")).expect("ok");
        assert!(crate::js::is_undefined(&v["prompt_tokens"]));
    }
    #[test]
    fn prototype_has_own() {
        let v = to_open_ai_usage(json!({}), json!("hasOwnProperty")).expect("ok");
        assert!(crate::js::is_undefined(&v["total_tokens"]));
    }
}
