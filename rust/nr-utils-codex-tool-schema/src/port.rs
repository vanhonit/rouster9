//! The Rust port of `open-sse/utils/codexToolSchema.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

mod walk;

/// Port of `hasUnicodePropertyEscape` (`open-sse/utils/codexToolSchema.js:23`).
pub fn has_unicode_property_escape(
    pattern: serde_json::Value,
) -> Result<serde_json::Value, String> {
    Ok(serde_json::Value::Bool(match pattern {
        serde_json::Value::String(s) => walk::unicode_escape(&s),
        value => nr_jsw::is_undefined(&value) && false,
    }))
}

/// Port of `stripCodexUnsupportedPatterns` (`open-sse/utils/codexToolSchema.js:79`).
pub fn strip_codex_unsupported_patterns(
    schema: serde_json::Value,
    stats: &mut serde_json::Value,
) -> Result<serde_json::Value, String> {
    let mut removed = stats.as_object_mut().and_then(|o| o.get_mut("removed"));
    let out = walk::strip(schema, &mut removed);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_unicode_property() {
        assert_eq!(
            has_unicode_property_escape(serde_json::json!(r"^\p{Cc}$")).ok(),
            Some(serde_json::json!(true))
        );
    }
    #[test]
    fn ignores_escaped_backslash() {
        assert_eq!(
            has_unicode_property_escape(serde_json::json!(r"^\\\\p{Cc}$")).ok(),
            Some(serde_json::json!(false))
        );
    }
    #[test]
    fn strips_nested_keywords() {
        let input = serde_json::json!({"properties":{"x":{"uniqueItems":true}}});
        assert_eq!(
            strip_codex_unsupported_patterns(input, &mut serde_json::json!({"removed":0})).ok(),
            Some(serde_json::json!({"properties":{"x":{}}}))
        );
    }
    #[test]
    fn strips_all_four_lookarounds_and_counts() {
        let input = serde_json::json!({
            "scriptName": {"type": "string", "pattern": "^(?!\\.\\.?$)[a-z0-9-]+$"},
            "lookahead": {"type": "string", "pattern": "^(?=abc)abc$"},
            "lookbehind": {"type": "string", "pattern": "(?<=prefix)suffix$"},
            "negativeLookbehind": {"type": "string", "pattern": "(?<!prefix)suffix$"}
        });
        let mut stats = serde_json::json!({"removed": 0});
        let stripped = strip_codex_unsupported_patterns(input, &mut stats).ok();
        assert_eq!(
            stripped,
            Some(serde_json::json!({
                "scriptName": {"type": "string"},
                "lookahead": {"type": "string"},
                "lookbehind": {"type": "string"},
                "negativeLookbehind": {"type": "string"}
            }))
        );
        assert_eq!(stats["removed"], 4);
    }
    #[test]
    fn keeps_escaped_character_class_and_non_capturing_patterns() {
        let input = serde_json::json!({
            "escaped": {"type": "string", "pattern": "^\\(?=literal$"},
            "characterClass": {"type": "string", "pattern": "^[(?=!<]+$"},
            "compatible": {"type": "string", "pattern": "^(?:abc|def)$"}
        });
        let mut stats = serde_json::json!({"removed": 0});
        let stripped = strip_codex_unsupported_patterns(input.clone(), &mut stats).ok();
        assert_eq!(stripped, Some(input));
        assert_eq!(stats["removed"], 0);
    }
}
