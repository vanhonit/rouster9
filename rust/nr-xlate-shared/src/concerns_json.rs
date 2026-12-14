//! The Rust port of `open-sse/translator/concerns/json.js`.

#![forbid(unsafe_code)]

/// Port of `safeParseJSON` (`open-sse/translator/concerns/json.js:2`).
///
/// JSON.parse's result is represented by serde_json::Value.  serde_json rejects
/// non-finite numbers, while V8 accepts an overflowing JSON number as Infinity;
/// the generated JSON bridge serialises that value as null, so preserve that
/// observable result here.
pub fn safe_parse_json(
    str: serde_json::Value,
    fallback: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !matches!(str, serde_json::Value::String(_)) {
        return Ok(str);
    }
    let serde_json::Value::String(text) = str else {
        unreachable!("checked string variant");
    };
    match nr_jsw::parse(&text) {
        Some(value) => Ok(value),
        None => {
            if looks_like_overflow_number(&text) {
                Ok(serde_json::Value::Null)
            } else {
                Ok(fallback)
            }
        }
    }
}

/// Detect the JSON number overflow case that V8 parses to Infinity. This is
/// intentionally conservative: malformed numbers must still select fallback.
fn looks_like_overflow_number(text: &str) -> bool {
    let trimmed = text.trim_matches(|c: char| c.is_ascii_whitespace());
    if trimmed.is_empty() || trimmed.contains(['{', '}', '[', ']', ':', ',', '"']) {
        return false;
    }
    let Ok(number) = trimmed.parse::<f64>() else {
        return false;
    };
    number.is_infinite() && trimmed.parse::<f64>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::safe_parse_json;
    use serde_json::json;

    #[test]
    fn parses_valid_json() {
        let result = safe_parse_json(json!(" {\"a\":1} "), json!(null));
        assert_eq!(result, Ok(json!({"a": 1})));
    }

    #[test]
    fn invalid_json_uses_fallback() {
        let result = safe_parse_json(json!("not json"), json!({"fallback": true}));
        assert_eq!(result, Ok(json!({"fallback": true})));
    }

    #[test]
    fn non_string_is_returned_unchanged() {
        let value = json!(["a", 1]);
        assert_eq!(safe_parse_json(value.clone(), json!(false)), Ok(value));
    }
}
