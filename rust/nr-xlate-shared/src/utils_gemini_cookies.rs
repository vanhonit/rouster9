//! Port of `open-sse/utils/geminiCookies.js`.
#![forbid(unsafe_code)]

mod helpers;

use serde_json::Value;

/// Port of `normalizeGeminiCookieInput` (`open-sse/utils/geminiCookies.js:18`).
pub fn normalize_gemini_cookie_input(
    raw: Value,
    cookie_name: Option<String>,
) -> Result<Value, String> {
    let raw = match raw {
        Value::String(value) => value,
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'trim')".into());
        }
        _ => return Err("TypeError: raw.trim is not a function".into()),
    };
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() {
        return Ok(Value::String(String::new()));
    }
    let pairs = helpers::cookie_pairs_from_json(&trimmed);
    if !pairs.is_empty() {
        return Ok(Value::String(pairs.join("; ")));
    }
    if trimmed.contains('=') {
        return Ok(Value::String(trimmed));
    }
    let name = cookie_name.unwrap_or_else(|| "__Secure-1PSID".to_owned());
    Ok(Value::String(format!("{name}={trimmed}")))
}

/// Port of `normalizeGeminiValidationCookie` (`open-sse/utils/geminiCookies.js:32`).
pub fn normalize_gemini_validation_cookie(raw: Value) -> Result<Value, String> {
    let raw = match raw {
        Value::String(value) => value,
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'trim')".into());
        }
        _ => return Err("TypeError: raw.trim is not a function".into()),
    };
    let stripped = helpers::strip_cookie_prefix(&raw);
    let cookie = normalize_gemini_cookie_input(Value::String(stripped), None)?;
    let cookie = cookie.as_str().unwrap_or("");
    let psid = cookie
        .split(';')
        .map(str::trim)
        .find(|part| part.to_ascii_lowercase().starts_with("__secure-1psid="));
    let valid = psid.is_some_and(|part| {
        part.split_once('=')
            .is_some_and(|(_, value)| !value.trim().is_empty())
    });
    if valid {
        Ok(Value::String(cookie.to_owned()))
    } else {
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_bare_cookie() {
        let result = normalize_gemini_cookie_input(json!(" abc "), None);
        assert_eq!(result, Ok(json!("__Secure-1PSID=abc")));
    }

    #[test]
    fn extracts_browser_json() {
        let result =
            normalize_gemini_cookie_input(json!(r#"{"cookies":{"a":" x ","b":""}}"#), None);
        assert_eq!(result, Ok(json!("a=x")));
    }

    #[test]
    fn validates_psid() {
        assert_eq!(
            normalize_gemini_validation_cookie(json!("Cookie: __Secure-1PSID=x")),
            Ok(json!("__Secure-1PSID=x"))
        );
    }
}
