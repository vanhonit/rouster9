//! The Rust port of `open-sse/shared/clineAuth.js`.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

const APP_VERSION: &str = "0.5.131";
// package.json "version" at the reference commit 4dc4d3d2 (lift obligation: the binary's own version)

/// Object spread of a JS string: its own enumerable index properties are UTF-16 code units, not
/// Rust Unicode scalar values. A lone surrogate remains the wire's `$utf16` marker.
fn string_spread(value: &Value) -> Vec<(String, Value)> {
    crate::js::string_units(value)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, unit)| (index.to_string(), crate::js::utf16_string(&[unit])))
        .collect()
}

fn spread_headers(extra: &Value) -> Map<String, Value> {
    if nr_jsw::is_undefined(extra) {
        return Map::new();
    }
    match extra {
        Value::Object(_) => match nr_jsw::spread(&Value::Object(Map::new()), extra) {
            Value::Object(map) => map,
            _ => Map::new(),
        },
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value.clone()))
            .collect(),
        Value::String(_) => string_spread(extra).into_iter().collect(),
        _ => Map::new(),
    }
}

fn access_token(token: &Value) -> String {
    let Some(token) = token.as_str() else {
        return String::new();
    };
    let trimmed = nr_jsw::trim(token);
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = nr_jsw::to_lower(trimmed);
    if lower.starts_with("workos:") {
        return trimmed.to_owned();
    }
    // `/^eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+/`: it is a PREFIX match. In particular, a
    // non-base64url byte after the first valid character of the second segment does not undo the
    // match (the old manual scan accidentally required the whole segment to be valid).
    let jwt = trimmed.strip_prefix("eyJ").is_some_and(|rest| {
        let bytes = rest.as_bytes();
        let Some(dot) = bytes.iter().position(|byte| *byte == b'.') else {
            return false;
        };
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
        !bytes[..dot].is_empty()
            && bytes[..dot].iter().all(|byte| allowed(*byte))
            && bytes.get(dot + 1).is_some_and(|byte| allowed(*byte))
    });
    if jwt {
        format!("workos:{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

// clineAuth.js:5-17
pub fn get_cline_access_token(token: Value) -> Result<Value, String> {
    Ok(Value::String(access_token(&token)))
}

// clineAuth.js:19-22
pub fn get_cline_authorization_header(token: Value) -> Result<Value, String> {
    let token = access_token(&token);
    if token.is_empty() {
        Ok(Value::String(String::new()))
    } else {
        Ok(Value::String(format!("Bearer {token}")))
    }
}

// clineAuth.js:24-43
pub fn build_cline_headers(token: Value, extra_headers: Value) -> Result<Value, String> {
    let authorization = access_token(&token);
    let mut headers = Map::new();
    headers.insert(
        "HTTP-Referer".into(),
        Value::String("https://cline.bot".into()),
    );
    headers.insert("X-Title".into(), Value::String("Cline".into()));
    headers.insert(
        "User-Agent".into(),
        Value::String(format!("9Router/{APP_VERSION}")),
    );
    headers.insert(
        "X-PLATFORM".into(),
        Value::String(nr_jsw::env::platform().to_owned()),
    );
    headers.insert(
        "X-PLATFORM-VERSION".into(),
        Value::String(nr_jsw::env::node_version().to_owned()),
    );
    headers.insert("X-CLIENT-TYPE".into(), Value::String("9router".into()));
    headers.insert("X-CLIENT-VERSION".into(), Value::String(APP_VERSION.into()));
    headers.insert("X-CORE-VERSION".into(), Value::String(APP_VERSION.into()));
    headers.insert("X-IS-MULTIROOT".into(), Value::String("false".into()));
    for (key, value) in spread_headers(&extra_headers) {
        headers.insert(key, value);
    }
    let mut result = Value::Object(headers);
    if !authorization.is_empty() {
        nr_jsw::props::set(
            &mut result,
            "Authorization",
            Value::String(format!("Bearer {authorization}")),
        )?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn string_extra_headers_use_index_keys() {
        let out = spread_headers(&json!("ab"));
        assert_eq!(out.get("0"), Some(&json!("a")));
        assert_eq!(out.get("1"), Some(&json!("b")));
    }

    #[test]
    fn astral_string_extra_headers_use_utf16_index_keys() {
        let out = spread_headers(&json!("😀"));
        assert_eq!(out.get("0"), Some(&json!({ "$utf16": [0xD83D] })));
        assert_eq!(out.get("1"), Some(&json!({ "$utf16": [0xDE00] })));
    }

    #[test]
    fn authorization_is_appended_after_spread() {
        let out = build_cline_headers(json!("token"), json!({"Authorization": "old"})).unwrap();
        let keys: Vec<_> = out.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys.last().map(String::as_str), Some("Authorization"));
        assert_eq!(out["Authorization"], json!("Bearer token"));
    }

    #[test]
    fn non_string_token_is_empty() {
        assert_eq!(get_cline_access_token(json!(42)).unwrap(), json!(""));
    }

    #[test]
    fn jwt_regex_accepts_a_valid_prefix_before_later_invalid_text() {
        let token = "eyJabc.d!later";
        assert_eq!(
            get_cline_access_token(json!(token)).unwrap(),
            json!(format!("workos:{token}"))
        );
    }
}
