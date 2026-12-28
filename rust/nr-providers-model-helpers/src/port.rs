//! The Rust port of `open-sse/providers/models/helpers.js`.
#![forbid(unsafe_code)]

use nr_jsw::{get_undefined, spread, truthy};
use nr_xlate_consts::formats::{CLAUDE, OPENAI, OPENAI_RESPONSES};
use serde_json::{Map, Value, json};

// `open-sse/providers/models/helpers.js:4`
const CODEX_REVIEW_SUFFIX: &str = "-review";

fn type_error(message: impl Into<String>) -> Result<Value, String> {
    Err(format!("TypeError: {}", message.into()))
}

fn strip_override(value: &str) -> String {
    let bytes = value.as_bytes();
    for start in 0..bytes.len() {
        if bytes[start] != b'(' {
            continue;
        }
        if let Some(end) = value[start + 1..].find(')') {
            let close = start + 1 + end;
            if !value[start + 1..close].contains('(')
                && value[close + 1..].chars().all(char::is_whitespace)
            {
                return value[..start].trim_end().to_string();
            }
        }
    }
    value.to_string()
}

fn base_model(value: &str) -> String {
    let clean = strip_override(value).trim().to_string();
    clean.rsplit('/').next().unwrap_or(&clean).to_string()
}

fn ascii_lower(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_ascii_lowercase()
            } else {
                c
            }
        })
        .collect()
}

// file.js:6-21
pub fn with_codex_review_models(models: Value) -> Result<Value, String> {
    let Some(items) = models.as_array() else {
        return type_error(if models.is_null() {
            "Cannot read properties of null (reading 'flatMap')"
        } else {
            "models.flatMap is not a function"
        });
    };
    let mut output = Vec::new();
    for model in items {
        let kind = get_undefined(model, "kind");
        let type_value = get_undefined(model, "type");
        let selected = if truthy(&kind) {
            kind
        } else if truthy(&type_value) {
            type_value
        } else {
            Value::String("llm".into())
        };
        let id = get_undefined(model, "id");
        let ends = match id.as_str() {
            Some(s) => s.ends_with(CODEX_REVIEW_SUFFIX),
            None => return type_error("Cannot read properties of undefined (reading 'endsWith')"),
        };
        if selected.as_str() != Some("llm") || ends {
            output.push(model.clone());
            continue;
        }
        let mut review = match model {
            Value::Object(_) => spread(model, &json!({})),
            _ => return type_error("Cannot convert undefined or null to object"),
        };
        let name = get_undefined(model, "name");
        let name = name.as_str().unwrap_or("undefined");
        let original_id = id.as_str().unwrap_or("undefined");
        let upstream = get_undefined(model, "upstreamModelId");
        let upstream = if truthy(&upstream) {
            upstream
        } else {
            Value::String(original_id.into())
        };
        if let Value::Object(ref mut object) = review {
            object.insert(
                "id".into(),
                Value::String(format!("{}{}", original_id, CODEX_REVIEW_SUFFIX)),
            );
            object.insert("name".into(), Value::String(format!("{} Review", name)));
            object.insert("upstreamModelId".into(), upstream);
            object.insert("quotaFamily".into(), Value::String("review".into()));
        }
        output.push(model.clone());
        output.push(review);
    }
    Ok(Value::Array(output))
}

fn classified_model(model_id: Value) -> Option<String> {
    if !truthy(&model_id) || model_id.as_str().is_none() {
        return None;
    }
    Some(base_model(model_id.as_str().unwrap_or_default()))
}

// file.js:24-29
pub fn is_muse_spark_model(model_id: Value) -> Result<Value, String> {
    let Some(base) = classified_model(model_id) else {
        return Ok(Value::Bool(false));
    };
    let lower = ascii_lower(&base);
    let prefix = lower.strip_prefix("muse").unwrap_or("");
    let rest = if let Some(rest) = prefix
        .strip_prefix('-')
        .or_else(|| prefix.strip_prefix('_'))
    {
        rest
    } else {
        prefix
    };
    let ok = rest.starts_with("spark") && rest[5..].is_empty_or_boundary();
    Ok(Value::Bool(ok))
}

trait Boundary {
    fn is_empty_or_boundary(&self) -> bool;
}
impl Boundary for str {
    fn is_empty_or_boundary(&self) -> bool {
        self.is_empty()
            || matches!(
                self.as_bytes().first(),
                Some(b'-' | b'_' | b':' | b'.' | b' ')
            )
    }
}

// file.js:33-38
pub fn is_deep_seek_model(model_id: Value) -> Result<Value, String> {
    let Some(base) = classified_model(model_id) else {
        return Ok(Value::Bool(false));
    };
    Ok(Value::Bool(base.starts_with("deepseek-")))
}

// file.js:44-49
pub fn is_opencode_free_tier_model(model_id: Value) -> Result<Value, String> {
    let Some(base) = classified_model(model_id) else {
        return Ok(Value::Bool(false));
    };
    Ok(Value::Bool(ascii_lower(&base).ends_with("-free")))
}

fn family(match_re: &str, formats: &[&str], target: Option<&str>) -> Value {
    let mut out = Map::new();
    out.insert("match".into(), json!({"$regexp": match_re}));
    out.insert("supportedFormats".into(), json!(formats));
    if let Some(target) = target {
        out.insert("targetFormat".into(), Value::String(target.into()));
    }
    Value::Object(out)
}

// file.js:62-66
pub fn opencode_family_formats(model_id: Value) -> Result<Value, String> {
    if !truthy(&model_id) || model_id.as_str().is_none() {
        return Ok(Value::Null);
    }
    let base = strip_override(model_id.as_str().unwrap_or_default())
        .trim()
        .to_string();
    let lower = ascii_lower(&base);
    if lower.starts_with("grok")
        || lower.starts_with("gpt")
        || lower.strip_prefix("muse").is_some_and(|rest| {
            let rest = rest.strip_prefix(['-', '_']).unwrap_or(rest);
            rest.starts_with("spark") || rest.starts_with("ember")
        })
    {
        return Ok(family(
            "/^(grok|gpt|muse[-_]?(spark|ember))/i",
            &[OPENAI_RESPONSES],
            Some(OPENAI_RESPONSES),
        ));
    }
    if base.starts_with("deepseek-v4-pro") || base.starts_with("deepseek-v4-flash") {
        return Ok(family(
            "/^deepseek-v4-(pro|flash)/",
            &[OPENAI, CLAUDE, OPENAI_RESPONSES],
            None,
        ));
    }
    if base.starts_with("minimax") || base.starts_with("qwen") {
        return Ok(family("/^(minimax|qwen)/", &[OPENAI, CLAUDE], None));
    }
    if lower.starts_with("claude-") {
        return Ok(family("/^claude-/i", &[CLAUDE], None));
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn muse() {
        assert_eq!(
            is_muse_spark_model(json!("muse-spark-1")).unwrap(),
            json!(true)
        );
    }
    #[test]
    fn deepseek() {
        assert_eq!(
            is_deep_seek_model(json!("deepseek-v4-pro(max)")).unwrap(),
            json!(true)
        );
    }
    #[test]
    fn free() {
        assert_eq!(
            is_opencode_free_tier_model(json!("x-free")).unwrap(),
            json!(true)
        );
    }
    #[test]
    fn families() {
        assert!(opencode_family_formats(json!("gpt-x")).unwrap().is_object());
    }
    #[test]
    fn codex() {
        assert_eq!(with_codex_review_models(json!([])).unwrap(), json!([]));
    }
}
