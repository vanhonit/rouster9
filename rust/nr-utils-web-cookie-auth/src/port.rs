//! The Rust port of `open-sse/utils/webCookieAuth.js`.
#![forbid(unsafe_code)]

use nr_jsw::{is_undefined, to_string, truthy};
use serde_json::{Map, Value, json};

fn string_method(v: &Value, method: &str) -> Result<String, String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        _ => Err(format!(
            "TypeError: {}.{} is not a function",
            to_string(v),
            method
        )),
    }
}

fn js_or_string(v: &Value) -> Result<String, String> {
    if !truthy(v) {
        return Ok(String::new());
    }
    string_method(v, "trim")
}

fn strip_syntax(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    let lower = t.to_ascii_lowercase();
    let without = if lower.starts_with("bearer ") {
        &t[7..]
    } else {
        t
    };
    let l = without.to_ascii_lowercase();
    if l.starts_with("cookie:") {
        without[7..].trim().to_string()
    } else {
        without.trim().to_string()
    }
}

/// Port of `stripCookieInputPrefix` (`open-sse/utils/webCookieAuth.js:5`).
pub fn strip_cookie_input_prefix(raw_value: Value) -> Result<Value, String> {
    Ok(Value::String(strip_syntax(&js_or_string(&raw_value)?)))
}

fn parse_json(s: &str) -> Result<Option<Value>, String> {
    let t = s.trim();
    if t.is_empty() || (!t.starts_with('[') && !t.starts_with('{')) {
        return Ok(None);
    }
    let mut parsed: Value = match serde_json::from_str(t) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if !parsed.is_array() {
        parsed = parsed.get("cookies").cloned().unwrap_or(Value::Null);
    }
    let Some(items) = parsed.as_array() else {
        return Ok(None);
    };
    if items.is_empty() {
        return Ok(Some(Value::String(String::new())));
    }
    let mut parts = Vec::with_capacity(items.len());
    for (i, entry) in items.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            return Err(format!(
                "Error: Invalid cookie JSON at index {i}: expected an object"
            ));
        };
        let Some(Value::String(name)) = obj.get("name") else {
            return Err(format!(
                "Error: Invalid cookie JSON at index {i}: missing required field 'name'"
            ));
        };
        if name.is_empty() {
            return Err(format!(
                "Error: Invalid cookie JSON at index {i}: missing required field 'name'"
            ));
        }
        let Some(Value::String(value)) = obj.get("value") else {
            return Err(format!(
                "Error: Invalid cookie JSON at index {i}: missing required field 'value'"
            ));
        };
        parts.push(format!("{name}={value}"));
    }
    Ok(Some(Value::String(parts.join("; "))))
}

/// Port of `parseJsonCookiesToHeader` (`open-sse/utils/webCookieAuth.js:25`).
pub fn parse_json_cookies_to_header(raw_value: Value) -> Result<Value, String> {
    let s = js_or_string(&raw_value)?;
    Ok(parse_json(&s)?.unwrap_or(Value::Null))
}

/// Port of `normalizeCookieHeaderInput` (`open-sse/utils/webCookieAuth.js:59`).
pub fn normalize_cookie_header_input(raw_value: Value) -> Result<Value, String> {
    let s = if raw_value.is_null() || is_undefined(&raw_value) {
        String::new()
    } else {
        to_string(&raw_value)
    };
    let stripped = strip_syntax(&s);
    if let Some(v) = parse_json(&stripped)? {
        return Ok(v);
    }
    if stripped.starts_with('[') || stripped.starts_with('{') {
        return Err("Error: Invalid cookie JSON: expected an array of cookie objects or an object with a cookies array".into());
    }
    Ok(Value::String(stripped))
}

/// Port of `normalizeSessionCookieHeader` (`open-sse/utils/webCookieAuth.js:69`).
pub fn normalize_session_cookie_header(
    raw_value: Value,
    default_cookie_name: Value,
) -> Result<Value, String> {
    let stripped = strip_syntax(&js_or_string(&raw_value)?);
    if stripped.is_empty() {
        return Ok(Value::String(String::new()));
    }
    if let Some(v) = parse_json(&stripped)? {
        return Ok(v);
    }
    if stripped.contains('=') {
        return Ok(Value::String(stripped));
    }
    Ok(Value::String(format!(
        "{}={stripped}",
        to_string(&default_cookie_name)
    )))
}

fn attr(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "path" | "domain" | "expires" | "max-age" | "secure" | "httponly" | "samesite"
    )
}

/// Port of `toPlaywrightCookies` (`open-sse/utils/webCookieAuth.js:103`).
pub fn to_playwright_cookies(raw_value: Value, default_domain: Value) -> Result<Value, String> {
    let raw = if truthy(&raw_value) {
        to_string(&raw_value)
    } else {
        String::new()
    };
    let domain = if truthy(&default_domain) {
        to_string(&default_domain)
    } else {
        String::new()
    };
    let bare = domain.strip_prefix('.').unwrap_or(&domain);
    let mut out = Vec::new();
    for part in raw.split(';') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        let Some(eq) = t.find('=') else { continue };
        if eq == 0 {
            continue;
        }
        let name = t[..eq].trim();
        let value = t[eq + 1..].trim();
        if name.is_empty() || value.is_empty() || attr(name) {
            continue;
        }
        let mut obj = Map::new();
        obj.insert("name".into(), json!(name));
        obj.insert("value".into(), json!(value));
        obj.insert(
            "domain".into(),
            json!(if name.starts_with("__Host-") {
                bare
            } else {
                &domain
            }),
        );
        obj.insert("path".into(), json!("/"));
        obj.insert("secure".into(), json!(true));
        out.push(Value::Object(obj));
    }
    Ok(Value::Array(out))
}

/// Port of `extractCookieValue` (`open-sse/utils/webCookieAuth.js:138`).
pub fn extract_cookie_value(raw_value: Value, cookie_name: Value) -> Result<Value, String> {
    let s = strip_syntax(&js_or_string(&raw_value)?);
    if s.is_empty() {
        return Ok(Value::String(String::new()));
    }
    if s.contains(';') {
        let name = string_method(&cookie_name, "replace")?;
        for part in s.split(';') {
            let p = part.trim();
            let prefix = name.clone() + "=";
            let rest = p.strip_prefix(&prefix).unwrap_or("");
            if !rest.is_empty() && p.starts_with(&prefix) {
                return Ok(Value::String(
                    rest.split_whitespace().next().unwrap_or("").to_string(),
                ));
            }
        }
        return Ok(Value::String(String::new()));
    }
    let prefix = format!("{}=", to_string(&cookie_name));
    if s.starts_with(&prefix) {
        return Ok(Value::String(s[prefix.len()..].to_string()));
    }
    Ok(Value::String(s))
}

/// Port of `buildGrokCookieHeader` (`open-sse/utils/webCookieAuth.js:164`).
pub fn build_grok_cookie_header(raw_value: Value) -> Result<Value, String> {
    let sso = extract_cookie_value(raw_value.clone(), Value::String("sso".into()))?;
    let Some(sso) = sso.as_str() else {
        return Ok(Value::String(String::new()));
    };
    if sso.is_empty() {
        return Ok(Value::String(String::new()));
    }
    let mut parts = vec![format!("sso={sso}")];
    let raw = to_string(&raw_value);
    for name in ["sso-rw", "cf_clearance", "__cf_bm"] {
        let marker = format!("{name}=");
        if raw.split(';').any(|p| p.trim().starts_with(&marker)) {
            let value =
                extract_cookie_value(Value::String(raw.clone()), Value::String(name.into()))?;
            if let Some(v) = value.as_str() {
                if v.is_empty() {
                    continue;
                }
                parts.push(format!("{name}={v}"));
            }
        }
    }
    Ok(Value::String(parts.join("; ")))
}

/// Port of `normalizeSessionCookieHeaders` (`open-sse/utils/webCookieAuth.js:184`).
pub fn normalize_session_cookie_headers(
    raw_values: Value,
    default_cookie_name: Value,
) -> Result<Value, String> {
    let values: Vec<Value> = match raw_values {
        Value::Array(values) => values,
        Value::String(value) => value
            .chars()
            .map(|c| Value::String(c.to_string()))
            .collect(),
        _ => return Err("TypeError: rawValues is not iterable".into()),
    };
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for raw in values {
        if !raw.is_string() {
            continue;
        }
        let normalized = normalize_session_cookie_header(raw.clone(), default_cookie_name.clone())?;
        let Some(s) = normalized.as_str() else {
            continue;
        };
        if s.is_empty() || seen.iter().any(|x| x == s) {
            continue;
        }
        seen.push(s.into());
        out.push(Value::String(s.into()));
    }
    Ok(Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strip() {
        assert_eq!(
            strip_cookie_input_prefix(json!("Bearer cookie: x=1")).unwrap(),
            json!("x=1")
        );
    }
    #[test]
    fn parse() {
        assert_eq!(
            parse_json_cookies_to_header(json!("[{\"name\":\"a\",\"value\":\"b\"}]")).unwrap(),
            json!("a=b")
        );
    }
    #[test]
    fn normalize() {
        assert_eq!(
            normalize_cookie_header_input(json!("x")).unwrap(),
            json!("x")
        );
    }
    #[test]
    fn session() {
        assert_eq!(
            normalize_session_cookie_header(json!("x"), json!("sso")).unwrap(),
            json!("sso=x")
        );
    }
    #[test]
    fn playwright() {
        assert_eq!(
            to_playwright_cookies(json!("a=b"), json!(".x")).unwrap()[0]["domain"],
            json!(".x")
        );
    }
    #[test]
    fn extract() {
        assert_eq!(
            extract_cookie_value(json!("a=1; sso=2"), json!("sso")).unwrap(),
            json!("2")
        );
    }
    #[test]
    fn grok() {
        assert_eq!(
            build_grok_cookie_header(json!("sso=x; sso-rw=y")).unwrap(),
            json!("sso=x; sso-rw=y")
        );
    }
    #[test]
    fn headers() {
        assert_eq!(
            normalize_session_cookie_headers(json!(["x", "x"]), json!("sso")).unwrap(),
            json!(["sso=x"])
        );
    }
}
