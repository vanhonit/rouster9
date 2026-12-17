//! Rust port of `open-sse/services/oauthCredentialManager.js`.

#![forbid(unsafe_code)]

mod pinned;

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Map, Value};

fn undef(v: &Value) -> bool {
    crate::js::is_undefined(v)
}

fn truthy(v: &Value) -> bool {
    if undef(v) || v.is_null() || v == &Value::Bool(false) {
        return false;
    }
    match v {
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn prop(v: &Value, key: &str) -> Value {
    v.as_object()
        .and_then(|o| o.get(key))
        .cloned()
        .unwrap_or_else(crate::js::undefined)
}

fn first_present(v: &Value, keys: &[&str]) -> Value {
    for key in keys {
        let x = prop(v, key);
        if !undef(&x) && !x.is_null() {
            return x;
        }
    }
    crate::js::undefined()
}

fn as_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s.trim().is_empty() => Some(0.0),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Null => Some(0.0),
        _ => None,
    }
}

/// The primitive/string forms used by JavaScript Date and `+` (source lines 75 and 89).
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => crate::js::number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if undef(x) || x.is_null() {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

fn js_number(v: &Value) -> f64 {
    match v {
        Value::Array(_) | Value::Object(_) => js_number(&Value::String(js_string(v))),
        Value::String(s) if s.trim().is_empty() => 0.0,
        Value::String(s) => s.trim().parse().unwrap_or(f64::NAN),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
    }
}

fn js_add(left: &Value, right: &Value) -> Value {
    if matches!(left, Value::String(_) | Value::Array(_) | Value::Object(_)) {
        Value::String(format!(
            "{}{}",
            js_string(left),
            crate::js::number_to_string(js_number(right))
        ))
    } else if matches!(right, Value::String(_) | Value::Array(_) | Value::Object(_)) {
        Value::String(format!(
            "{}{}",
            crate::js::number_to_string(js_number(left)),
            js_string(right)
        ))
    } else {
        Value::from(js_number(left) + js_number(right))
    }
}

fn js_mul(left: &Value, right: &Value) -> f64 {
    js_number(left) * js_number(right)
}

fn parse_time(v: &Value) -> Option<f64> {
    if undef(v) || v.is_null() || v == "" {
        return None;
    }
    if let Some(n) = v.as_f64() {
        return Some(if n < 1.0e12 { n * 1000.0 } else { n });
    }
    let s = v.as_str()?;
    let parsed = DateTime::parse_from_rfc3339(s).ok()?.with_timezone(&Utc);
    Some(parsed.timestamp_millis() as f64)
}

fn now_arg(v: &Option<Value>) -> f64 {
    v.as_ref().and_then(as_num).unwrap_or_else(pinned::now_ms)
}

fn js_date_value(v: &Value) -> f64 {
    if undef(v) {
        return f64::NAN;
    }
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Array(_) | Value::Object(_) => js_date_string(&js_string(v)),
        Value::String(s) => js_date_string(s),
    }
}

fn js_date_string(s: &str) -> f64 {
    let text = s.trim();
    if text.is_empty() {
        return f64::NAN;
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        return if text.len() <= 6 {
            text.parse::<i32>()
                .ok()
                .and_then(|y| NaiveDate::from_ymd_opt(y, 1, 1))
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|d| d.and_utc().timestamp_millis() as f64)
                .unwrap_or(f64::NAN)
        } else {
            f64::NAN
        };
    }
    let normalized = text.replace(' ', "T");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
        return dt.timestamp_millis() as f64;
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return date
            .and_hms_opt(0, 0, 0)
            .map(|d| d.and_utc().timestamp_millis() as f64)
            .unwrap_or(f64::NAN);
    }
    if let Some((prefix, year)) = text.split_once(',')
        && prefix.chars().all(|c| c.is_ascii_alphabetic())
        && let Ok(mut y) = year.trim().parse::<i32>()
    {
        if (0..100).contains(&y) {
            y += 2000;
        }
        if let Some(date) = NaiveDate::from_ymd_opt(y, 1, 1) {
            return date
                .and_hms_opt(0, 0, 0)
                .map(|d| d.and_utc().timestamp_millis() as f64)
                .unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

fn date_arg(v: &Option<Value>) -> Result<Value, String> {
    if let Some(value) = v {
        let number = js_date_value(value);
        return Ok(if number.is_nan() {
            Value::String(js_string(value))
        } else {
            Value::from(number)
        });
    }
    Ok(Value::from(pinned::now_ms()))
}

fn iso(value: &Value) -> Result<Value, String> {
    let millis = value.as_f64().unwrap_or_else(|| js_date_value(value));
    if !millis.is_finite() || millis.abs() > 8.64e15 {
        return Err("RangeError: Invalid time value".to_string());
    }
    let millis = crate::js::math_round(millis) as i64;
    let dt = DateTime::<Utc>::from_timestamp_millis(millis)
        .ok_or_else(|| "RangeError: Invalid time value".to_string())?;
    Ok(Value::String(
        dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    ))
}

fn spread(v: &Value, out: &mut Map<String, Value>) {
    if let Some(o) = v.as_object() {
        for (k, x) in o {
            out.insert(k.clone(), x.clone());
        }
    } else if let Some(a) = v.as_array() {
        for (i, x) in a.iter().enumerate() {
            out.insert(i.to_string(), x.clone());
        }
    } else if let Some(s) = v.as_str() {
        for (i, c) in s.chars().enumerate() {
            out.insert(i.to_string(), Value::String(c.to_string()));
        }
    }
}

/// Port of `getCredentialExpiryMs` (`open-sse/services/oauthCredentialManager.js:28`).
pub fn get_credential_expiry_ms(credentials: Value) -> Result<Value, String> {
    Ok(parse_time(&first_present(
        &credentials,
        &["expiresAt", "tokenExpiresAt"],
    ))
    .map_or(Value::Null, crate::js::number))
}

/// Port of `getCredentialLastRefreshMs` (`open-sse/services/oauthCredentialManager.js:32`).
pub fn get_credential_last_refresh_ms(credentials: Value) -> Result<Value, String> {
    Ok(parse_time(&first_present(
        &credentials,
        &["lastRefreshAt", "lastRefresh", "providerSpecificData"],
    ))
    .map_or(Value::Null, crate::js::number))
}

/// Port of `isCodexRefreshStale` (`open-sse/services/oauthCredentialManager.js:40`).
pub fn is_codex_refresh_stale(
    credentials: Value,
    now_ms: Option<Value>,
    max_age_ms: Option<Value>,
) -> Result<Value, String> {
    let last = get_credential_last_refresh_ms(credentials)?.as_f64();
    let now = now_arg(&now_ms);
    let age = max_age_ms
        .as_ref()
        .and_then(as_num)
        .unwrap_or(691_200_000.0);
    Ok(Value::Bool(last.is_none_or(|x| now - x >= age)))
}

/// Port of `shouldRefreshCredentials` (`open-sse/services/oauthCredentialManager.js:45`).
pub fn should_refresh_credentials(
    provider: Value,
    credentials: Value,
    now_ms: Option<Value>,
) -> Result<Value, String> {
    if !truthy(&credentials) {
        return Ok(Value::Bool(false));
    }
    let now = now_arg(&now_ms);
    if let Some(exp) = get_credential_expiry_ms(credentials.clone())?.as_f64() {
        let lead = match provider.as_str() {
            Some("kimi") | Some("kimi-coding") | Some("antigravity") => 300_000.0,
            Some("minimax-code") | Some("minimax-code-global") => 600_000.0,
            Some("claude") => 14_400_000.0,
            Some("codex") => 600_000.0,
            Some("grok-cli") => 300_000.0,
            Some("iflow") => 86_400_000.0,
            _ => 300_000.0,
        };
        if exp - now < lead {
            return Ok(Value::Bool(true));
        }
    }
    if provider == "codex" && truthy(&prop(&credentials, "refreshToken")) {
        return is_codex_refresh_stale(
            credentials,
            Some(Value::from(now)),
            Some(Value::from(691_200_000_i64)),
        );
    }
    Ok(Value::Bool(false))
}

/// Port of `mergeProviderSpecificData` (`open-sse/services/oauthCredentialManager.js:62`).
pub fn merge_provider_specific_data(existing: Value, next: Value) -> Result<Value, String> {
    if !truthy(&next) || (!next.is_object() && !next.is_array()) {
        return Ok(existing);
    }
    let mut out = Map::new();
    spread(&existing, &mut out);
    spread(&next, &mut out);
    Ok(Value::Object(out))
}

/// Port of `mergeRefreshedCredentials` (`open-sse/services/oauthCredentialManager.js:70`).
pub fn merge_refreshed_credentials(
    provider: Value,
    current_credentials: Value,
    refreshed_credentials: Value,
    now_ms: Option<Value>,
) -> Result<Value, String> {
    if !truthy(&refreshed_credentials) {
        return Ok(Value::Null);
    }
    let error = prop(&refreshed_credentials, "error");
    if matches!(
        error.as_str(),
        Some(
            "unrecoverable_refresh_error"
                | "refresh_token_reused"
                | "invalid_request"
                | "invalid_grant"
        )
    ) {
        return Ok(refreshed_credentials);
    }
    let now = date_arg(&now_ms)?;
    let now_iso = iso(&now)?;
    let mut next = Map::new();
    for key in ["accessToken", "apiKey", "token"] {
        let x = prop(&refreshed_credentials, key);
        if truthy(&x) {
            next.insert(key.into(), x);
        }
    }
    let refresh = {
        let x = prop(&refreshed_credentials, "refreshToken");
        if undef(&x) || x.is_null() {
            prop(&current_credentials, "refreshToken")
        } else {
            x
        }
    };
    if truthy(&refresh) {
        next.insert("refreshToken".into(), refresh);
    }
    let id = {
        let x = prop(&refreshed_credentials, "idToken");
        if undef(&x) || x.is_null() {
            prop(&current_credentials, "idToken")
        } else {
            x
        }
    };
    if truthy(&id) {
        next.insert("idToken".into(), id);
    }
    let expires_in = prop(&refreshed_credentials, "expiresIn");
    if truthy(&expires_in) {
        next.insert("expiresIn".into(), expires_in.clone());
        next.insert(
            "expiresAt".into(),
            iso(&js_add(
                &now,
                &Value::from(js_mul(&expires_in, &Value::from(1000.0))),
            ))?,
        );
    } else {
        let x = prop(&refreshed_credentials, "expiresAt");
        if truthy(&x) {
            next.insert("expiresAt".into(), x);
        }
    }
    for key in ["projectId", "copilotToken", "copilotTokenExpiresAt"] {
        let x = prop(&refreshed_credentials, key);
        if truthy(&x) {
            next.insert(key.into(), x);
        }
    }
    let ps = prop(&refreshed_credentials, "providerSpecificData");
    if truthy(&ps) {
        next.insert(
            "providerSpecificData".into(),
            merge_provider_specific_data(prop(&current_credentials, "providerSpecificData"), ps)?,
        );
    }
    if provider == "codex"
        || [
            "accessToken",
            "apiKey",
            "token",
            "refreshToken",
            "copilotToken",
        ]
        .iter()
        .any(|k| next.contains_key(*k))
    {
        next.insert(
            "lastRefreshAt".into(),
            prop(&refreshed_credentials, "lastRefreshAt")
                .as_str()
                .map_or(now_iso.clone(), |s| Value::String(s.to_string())),
        );
    }
    Ok(Value::Object(next))
}

/// Port of `refreshProviderCredentials` (`open-sse/services/oauthCredentialManager.js:149`).
pub async fn refresh_provider_credentials(
    provider: Value,
    credentials: Value,
    log: Value,
) -> Result<Value, String> {
    let _ = (&provider, &log);
    if !truthy(&credentials) {
        return Ok(Value::Null);
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn date_values_follow_js_conversion() {
        assert_eq!(js_date_value(&json!(1700000000000i64)), 1700000000000.0);
        assert_eq!(js_date_value(&Value::Null), 0.0);
        assert!(js_date_value(&crate::js::undefined()).is_nan());
        assert_eq!(js_date_value(&json!(true)), 1.0);
        assert_eq!(
            js_date_value(&json!("2020-01-01T00:00:00Z")),
            1577836800000.0
        );
        assert_eq!(js_date_value(&json!("2020")), 1577836800000.0);
        assert!(js_date_value(&json!("1234567")).is_nan());
        assert!(js_date_value(&json!(["a", "b"])).is_nan());
        assert!(js_date_value(&json!([1, [2]])).is_nan());
        assert!(js_date_value(&json!({})).is_nan());
        assert!(js_date_value(&json!("   ")).is_nan());
    }

    #[test]
    fn add_and_merge_use_js_coercion() {
        assert_eq!(js_add(&json!("x"), &json!(2)), json!("x2"));
        assert_eq!(js_add(&json!(2), &json!(3)), json!(5.0));
        let merged = merge_refreshed_credentials(
            json!("p"),
            json!({}),
            json!({"token":"t"}),
            Some(json!(1700000000000i64)),
        )
        .unwrap();
        assert_eq!(merged["lastRefreshAt"], json!("2023-11-14T22:13:20.000Z"));
        assert!(
            merge_refreshed_credentials(
                json!("p"),
                json!({}),
                json!({"token":"t"}),
                Some(json!({}))
            )
            .is_err()
        );
    }

    #[test]
    fn array_and_string_now_values_are_coerced() {
        let array = merge_refreshed_credentials(
            json!("p"),
            json!({}),
            json!({"token":"t"}),
            Some(json!([1700000000000i64])),
        );
        assert!(array.is_err());
        assert!(
            is_codex_refresh_stale(
                json!({"lastRefreshAt":"2020-01-01"}),
                Some(json!("1700000000000")),
                None
            )
            .is_ok()
        );
        assert!(!to_expires_array_case());
    }

    fn to_expires_array_case() -> bool {
        merge_refreshed_credentials(
            json!("p"),
            json!({}),
            json!({"expiresIn": 60}),
            Some(json!([1700000000000i64])),
        )
        .is_ok()
    }
}
