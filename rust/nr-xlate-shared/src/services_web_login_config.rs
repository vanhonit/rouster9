//! Port of `open-sse/services/webLoginConfig.js`.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

fn token_source(kind: &str, name: &str, optional: bool) -> Value {
    let mut source = serde_json::Map::new();
    source.insert("type".into(), Value::String(kind.into()));
    source.insert("name".into(), Value::String(name.into()));
    if optional {
        source.insert("optional".into(), Value::Bool(true));
    }
    Value::Object(source)
}

fn js_string_length(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Port of `validateToken` (`open-sse/services/webLoginConfig.js:52-60`).
pub fn validate_token(value: Value) -> Result<Value, String> {
    let Value::String(raw) = value else {
        return Ok(Value::Bool(false));
    };
    if raw.trim().is_empty() {
        return Ok(Value::Bool(false));
    }
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(object)) => match object.get("value") {
            Some(Value::String(token)) => Ok(Value::Bool(js_string_length(token) >= 20)),
            _ => Ok(Value::Bool(js_string_length(&raw) >= 20)),
        },
        Ok(_) => Ok(Value::Bool(js_string_length(&raw) >= 20)),
        Err(_) => Ok(Value::Bool(js_string_length(&raw) >= 20)),
    }
}

fn js_to_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(true) => 1.0,
        Value::Bool(false) => 0.0,
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::String(string) => {
            let trimmed = string.trim();
            if trimmed.is_empty() {
                0.0
            } else {
                trimmed.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Value::Array(items) => {
            let text = items
                .iter()
                .map(|item| match item {
                    Value::Null => String::new(),
                    Value::String(string) => string.clone(),
                    _ => String::new(),
                })
                .collect::<Vec<_>>()
                .join(",");
            js_to_number(&Value::String(text))
        }
        Value::Object(_) => f64::NAN,
    }
}

/// Port of `validateCookie` (`open-sse/services/webLoginConfig.js:74`).
pub fn validate_cookie(value: Value) -> Result<Value, String> {
    Ok(Value::Bool(js_to_number(&value) > 0.0))
}

fn function_marker(name: &str) -> Value {
    json!({"$function": name})
}

fn validated_config(mut value: Value, validator: &str) -> Value {
    if let Value::Object(ref mut object) = value {
        object.insert("validateToken".into(), function_marker(validator));
    }
    value
}

fn validated_token_source(mut value: Value, validator: &str) -> Value {
    if let Value::Object(ref mut object) = value {
        object.insert("validateCookie".into(), function_marker(validator));
    }
    value
}

fn config(
    login_url: &str,
    domain: &str,
    sources: Vec<Value>,
    credential_from: Option<&str>,
) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("loginUrl".into(), Value::String(login_url.into()));
    out.insert("cookieDomain".into(), Value::String(domain.into()));
    out.insert("tokenSources".into(), Value::Array(sources));
    if let Some(value) = credential_from {
        out.insert("credentialFrom".into(), Value::String(value.into()));
    }
    Value::Object(out)
}

// open-sse/services/webLoginConfig.js:11-77
fn web_login_config(provider_id: &str) -> Option<Value> {
    match provider_id {
        "grok-web" => Some(config(
            "https://grok.com/",
            ".grok.com",
            vec![token_source("cookie", "sso", false)],
            None,
        )),
        "chatgpt-web" => Some(config(
            "https://chatgpt.com/",
            ".chatgpt.com",
            vec![token_source(
                "cookie",
                "__Secure-next-auth.session-token",
                false,
            )],
            None,
        )),
        "gemini-web" => Some(config(
            "https://gemini.google.com/",
            ".google.com",
            vec![
                token_source("cookie", "__Secure-1PSID", false),
                token_source("cookie", "__Secure-1PSIDTS", true),
            ],
            None,
        )),
        "muse-web" => Some(config(
            "https://muse.ai/",
            ".muse.ai",
            vec![
                token_source("cookie", "hatch_sess", false),
                token_source("cookie", "hatch_gw", true),
                token_source("cookie", "hatch_vml", true),
                token_source("cookie", "hatch_native_auth_device", true),
            ],
            None,
        )),
        "deepseek-web" => Some(validated_config(
            config(
                "https://chat.deepseek.com/sign_in",
                ".deepseek.com",
                vec![token_source("localStorage", "userToken", false)],
                Some("localStorageValue"),
            ),
            "validateToken",
        )),
        "uc-web" => Some(config(
            "https://uncensored.com/",
            ".uncensored.com",
            vec![
                token_source("cookie", "__client", false),
                validated_token_source(
                    token_source("cookie", "__client_uat", false),
                    "validateCookie",
                ),
            ],
            None,
        )),
        _ => None,
    }
}

/// Port of `getWebLoginConfig` (`open-sse/services/webLoginConfig.js:80`).
pub fn get_web_login_config(provider_id: Value) -> Result<Value, String> {
    let Some(provider_id) = provider_id.as_str() else {
        return Ok(Value::Null);
    };
    Ok(web_login_config(provider_id).unwrap_or(Value::Null))
}

/// Port of `listWebLoginProviders` (`open-sse/services/webLoginConfig.js:84`).
pub fn list_web_login_providers() -> Result<Value, String> {
    Ok(json!([
        "grok-web",
        "chatgpt-web",
        "gemini-web",
        "muse-web",
        "deepseek-web",
        "uc-web"
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bool_result(result: Result<Value, String>) -> bool {
        result
            .expect("validator should not fail")
            .as_bool()
            .unwrap_or(false)
    }

    #[test]
    fn validate_token_rejects_non_string_and_blank() {
        assert!(!bool_result(validate_token(Value::Null)));
        assert!(!bool_result(validate_token(json!("   "))));
    }

    #[test]
    fn validate_token_uses_json_value_string() {
        assert!(bool_result(validate_token(json!(
            r#"{"value":"12345678901234567890"}"#
        ))));
        assert!(!bool_result(validate_token(json!(r#"{"value":"short"}"#))));
    }

    #[test]
    fn validate_token_falls_back_to_raw_for_json_without_string_value() {
        assert!(bool_result(validate_token(json!(
            r#"{"other":"12345678901234567890"}"#
        ))));
        assert!(bool_result(validate_token(json!(
            r#"12345678901234567890"#
        ))));
        assert!(!bool_result(validate_token(json!(r#"{"value":12}"#))));
    }

    #[test]
    fn validate_token_falls_back_to_raw_after_parse_failure() {
        assert!(bool_result(validate_token(json!(
            "12345678901234567890-not-json"
        ))));
        assert!(!bool_result(validate_token(json!("not-json"))));
    }

    #[test]
    fn validate_cookie_applies_js_number_and_positive_check() {
        assert!(bool_result(validate_cookie(json!(1))));
        assert!(bool_result(validate_cookie(json!(" 2 "))));
        assert!(!bool_result(validate_cookie(json!(0))));
        assert!(!bool_result(validate_cookie(json!("nope"))));
        assert!(!bool_result(validate_cookie(Value::Null)));
        assert!(!bool_result(validate_cookie(json!({"value": 2}))));
    }
}
