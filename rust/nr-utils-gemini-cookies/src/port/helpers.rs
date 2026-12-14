use serde_json::Value;

pub fn cookie_pairs_from_json(raw: &str) -> Vec<String> {
    if !raw.starts_with('{') {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let cookies = match parsed.get("cookies") {
        Some(Value::Object(value)) => value,
        _ => match parsed.as_object() {
            Some(value) => value,
            None => return Vec::new(),
        },
    };
    cookies
        .iter()
        .filter_map(|(name, value)| match value {
            Value::String(value) if !value.trim().is_empty() => {
                Some(format!("{}={}", name, value.trim()))
            }
            _ => None,
        })
        .collect()
}

pub fn strip_cookie_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("cookie:") {
        trimmed[7..].to_owned()
    } else {
        trimmed.to_owned()
    }
}
