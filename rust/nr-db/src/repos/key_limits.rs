//! Port of `src/shared/utils/keyLimits.js`: the spending limit and expiry of an API key.
use super::api_keys_repo::limit_period_start_ms;
use crate::js;
use chrono::{DateTime, NaiveDate};
use serde_json::{Map, Value, json};

pub use super::api_keys_repo::is_key_expired;

const TYPES: [&str; 2] = ["usd", "tokens"];
const RESETS: [&str; 4] = ["never", "daily", "weekly", "monthly"];
const MAX_USD: f64 = 1_000_000.0;
const MAX_TOKENS: f64 = 1_000_000_000_000.0;

/// The end of `limitPeriodBounds` (keyLimits.js:10-19); `None` for "never".
fn limit_period_end_ms(reset: &Value, now_ms: i64) -> Option<i64> {
    let start = limit_period_start_ms(reset, now_ms)?;
    let (year, month, day, ..) = js::local_parts(start);
    let days = js::days_from_civil(year, month + 1, day);
    Some(match reset.as_str()? {
        "daily" => js::local_ms_of_days(days + 1),
        "weekly" => js::local_ms_of_days(days + 7),
        _ if month == 11 => js::local_ms(year + 1, 0, 1, 0, 0, 0),
        _ => js::local_ms(year, month + 1, 1, 0, 0, 0),
    })
}

/// keyLimits.js:35-52 `keyLimitStatus`; `usage` is `{ cost, tokens }` of the current period.
pub fn key_limit_status(key: &Value, usage: &Value, now_ms: i64) -> Value {
    let (limit, expires_at) = (js::get(key, "limit"), js::get(key, "expiresAt"));
    let expired = is_key_expired(key, now_ms as f64);
    if !js::truthy(limit) {
        return if js::truthy(expires_at) {
            json!({"expired": expired, "expiresAt": expires_at, "limit": null})
        } else {
            Value::Null
        };
    }
    let tokens = js::get(limit, "type") == "tokens";
    let used = js::get(usage, if tokens { "tokens" } else { "cost" });
    let used = if js::truthy(used) {
        js::to_number(used)
    } else {
        0.0
    };
    let value = js::to_number(js::get(limit, "value"));
    let end = limit_period_end_ms(js::get(limit, "reset"), now_ms);
    json!({
        "expired": expired,
        "expiresAt": expires_at,
        "limit": limit,
        "used": js::number(used),
        "ratio": js::number(used / value),
        "blocked": used >= value,
        "resetsAt": end.map(js::iso_string),
    })
}

/// `n` with `places` decimals, half away from zero on its shortest decimal form, as `Intl` rounds.
fn round_decimal(n: f64, places: usize) -> String {
    let text = format!("{n}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let padded = fraction.bytes().chain(std::iter::repeat(b'0')).take(places);
    let mut digits: Vec<u8> = whole.bytes().chain(padded).collect();
    if fraction.as_bytes().get(places).is_some_and(|d| *d >= b'5') {
        let nines = digits.iter().rev().take_while(|d| **d == b'9').count();
        let kept = digits.len() - nines;
        digits[kept..].fill(b'0');
        match kept.checked_sub(1) {
            Some(last) => digits[last] += 1,
            None => digits.insert(0, b'1'),
        }
    }
    let mut out: String = digits.into_iter().map(char::from).collect();
    if places > 0 {
        out.insert(out.len() - places, '.');
    }
    out
}

/// keyLimits.js:55-62 `formatLimitAmount`: "$3.20" / "1.2M tokens".
pub fn format_limit_amount(kind: &str, n: f64) -> String {
    if kind != "tokens" {
        let text = round_decimal(n, 2);
        let whole = text.len() - 3;
        let mut out = String::from("$");
        for (i, c) in text.chars().enumerate() {
            if i > 0 && i < whole && (whole - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        return out;
    }
    let units = ["", "K", "M", "B", "T"];
    let mut scale = 1.0;
    for (i, unit) in units.iter().enumerate() {
        let text = round_decimal(n / scale, 1);
        if i + 1 == units.len() || text.find('.').is_some_and(|whole| whole <= 3) {
            return format!("{}{unit} tokens", text.trim_end_matches(".0"));
        }
        scale *= 1000.0;
    }
    unreachable!("the last unit always returns")
}

/// keyLimits.js:64-76 `parseLimit`
fn parse_limit(input: &Value) -> Result<Value, String> {
    if input.is_null() {
        return Ok(Value::Null);
    }
    if !js::is_object(input) {
        return Err("limit must be an object or null".into());
    }
    let one_of = |key: &str, allowed: &[&str]| {
        let found = js::get(input, key).as_str();
        found
            .filter(|value| allowed.contains(value))
            .ok_or_else(|| format!("limit.{key} must be one of: {}", allowed.join(", ")))
    };
    let kind = one_of("type", &TYPES)?;
    let reset = one_of("reset", &RESETS)?;
    let n = js::to_number(&js::get_undefined(input, "value"));
    let max = if kind == "tokens" {
        MAX_TOKENS
    } else {
        MAX_USD
    };
    if !(n > 0.0 && n <= max) {
        return Err(format!("Limit must be greater than 0 and at most {max}"));
    }
    if kind == "tokens" && n.fract() != 0.0 {
        return Err("Token limit must be a whole number".into());
    }
    Ok(json!({"type": kind, "value": js::number(n), "reset": reset}))
}

/// keyLimits.js:79-101 `validateKeyLimitInput`: only the fields present in `body`. The original
/// reads any date V8 can parse; this reads `2027-01-31` and full ISO timestamps with a zone.
pub fn validate_key_limit_input(body: &Value) -> Result<Map<String, Value>, String> {
    let mut value = Map::new();
    if js::has_own(body, "limit") {
        value.insert("limit".into(), parse_limit(js::get(body, "limit"))?);
    }
    if js::has_own(body, "expiresAt") {
        let expires_at = match js::get(body, "expiresAt") {
            Value::Null => Value::Null,
            Value::String(text) if text.is_empty() => Value::Null,
            Value::String(text) => {
                let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok();
                let ms = match day.and_then(|day| day.and_hms_opt(0, 0, 0)) {
                    Some(midnight) => Some(midnight.and_utc().timestamp_millis()),
                    None => DateTime::parse_from_rfc3339(text)
                        .ok()
                        .map(|time| time.timestamp_millis()),
                };
                json!(js::iso_string(ms.ok_or("expiresAt must be a valid date")?))
            }
            _ => return Err("expiresAt must be a valid date".into()),
        };
        value.insert("expiresAt".into(), expires_at);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected texts are what Node 24 printed for `formatLimitAmount`.
    #[test]
    fn amounts_are_written_like_intl() {
        for (n, text) in [
            (0.0, "$0.00"),
            (3.2, "$3.20"),
            (1.005, "$1.01"),
            (0.125, "$0.13"),
            (0.004, "$0.00"),
            (9.995, "$10.00"),
            (999.999, "$1,000.00"),
            (1_234_567.891, "$1,234,567.89"),
        ] {
            assert_eq!(format_limit_amount("usd", n), text);
        }
        for (n, text) in [
            (0.0, "0 tokens"),
            (999.0, "999 tokens"),
            (1000.0, "1K tokens"),
            (1250.0, "1.3K tokens"),
            (999_949.0, "999.9K tokens"),
            (999_950.0, "1M tokens"),
            (1_200_000.0, "1.2M tokens"),
            (1_000_000_000_000.0, "1T tokens"),
        ] {
            assert_eq!(format_limit_amount("tokens", n), text);
        }
    }
}
