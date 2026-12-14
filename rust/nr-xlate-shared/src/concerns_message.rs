//! The Rust port of `open-sse/translator/concerns/message.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

use regex::RegexBuilder;
use serde_json::Value;

// file.js:4-7
/// Port of `stripAnthropicBillingHeader` (`open-sse/translator/concerns/message.js:4`).
pub fn strip_anthropic_billing_header(text: Value) -> Result<Value, String> {
    let Value::String(text) = text else {
        return Ok(Value::String(String::new()));
    };
    let re = RegexBuilder::new(
        r"^[xX]-[aA][nN][tT][hH][rR][oO][pP][iI][cC]-[bB][iI][lL][lL][iI][nN][gG]-[hH][eE][aA][dD][eE][rR]:[^\n]*(?:\r?\n)?",
    )
    .build()
        .map_err(|error| format!("Error: {error}"))?;
    Ok(Value::String(re.replace(&text, "").into_owned()))
}

// file.js:11-14
/// Port of `collapseTextParts` (`open-sse/translator/concerns/message.js:11`).
pub fn collapse_text_parts(parts: Value, opts: Option<Value>) -> Result<Value, String> {
    let Value::Array(parts) = parts else {
        if parts.is_null() {
            return Err("TypeError: Cannot read properties of null (reading 'length')".into());
        }
        return Ok(parts);
    };
    if parts.len() != 1 {
        return Ok(Value::Array(parts));
    }
    let Some(Value::Object(first)) = parts.first() else {
        return Ok(Value::Array(parts));
    };
    if nr_jsw::get_undefined(&Value::Object(first.clone()), "type")
        != Value::String(nr_xlate_consts::OPENAI_BLOCK::TEXT.to_string())
    {
        return Ok(Value::Array(parts));
    }
    let preserve = opts
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|object| object.get("preserveCacheControl"))
        .is_some_and(nr_jsw::truthy);
    let has_cache_control = first.get("cache_control").is_some_and(nr_jsw::truthy);
    if preserve && has_cache_control {
        return Ok(Value::Array(parts));
    }
    Ok(first.get("text").cloned().unwrap_or_else(nr_jsw::undefined))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strips_header_once_and_case_insensitively() {
        assert_eq!(
            strip_anthropic_billing_header(json!("X-ANTHROPIC-BILLING-HEADER: abc\nbody")),
            Ok(json!("body"))
        );
    }

    #[test]
    fn non_string_becomes_empty() {
        assert_eq!(strip_anthropic_billing_header(json!(null)), Ok(json!("")));
    }

    #[test]
    fn collapses_text_part() {
        assert_eq!(
            collapse_text_parts(json!([{"type": "text", "text": "hello"}]), None),
            Ok(json!("hello"))
        );
    }

    #[test]
    fn preserves_cache_control_when_requested() {
        let part = json!({"type": "text", "text": "hello", "cache_control": {"type": "ephemeral"}});
        assert_eq!(
            collapse_text_parts(
                json!([part.clone()]),
                Some(json!({"preserveCacheControl": true}))
            ),
            Ok(json!([part]))
        );
    }
}
