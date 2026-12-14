//! Helpers shared by the two Kiro request translators of the hub crate (`claude_to_kiro`,
//! `openai_to_kiro`): JS semantics the sources lean on, written once.

use nr_jsw::{get_undefined, is_undefined, to_string};
use nr_xlate_shared::rng;
use serde_json::{Value, json};

/// V8's message for a property read on null/undefined.
pub fn read_err(v: &Value, key: &str) -> String {
    let base = if v.is_null() { "null" } else { "undefined" };
    format!("TypeError: Cannot read properties of {base} (reading '{key}')")
}

/// `v.key` with V8's TypeError on null/undefined.
pub fn prop(v: &Value, key: &str) -> Result<Value, String> {
    if v.is_null() || is_undefined(v) {
        return Err(read_err(v, key));
    }
    Ok(get_undefined(v, key))
}

/// `v?.key`.
pub fn opt(v: &Value, key: &str) -> Value {
    get_undefined(v, key)
}

/// `a === b` for values that cross the wire (objects are distinct references).
pub fn strict_eq(a: &Value, b: &Value) -> bool {
    if nr_jsw::is_object(a) || nr_jsw::is_object(b) {
        return false;
    }
    if a.get("$num").is_some() || b.get("$num").is_some() {
        return false;
    }
    a == b
}

/// `x === "literal"`.
pub fn is(v: &Value, s: &str) -> bool {
    v.as_str() == Some(s)
}

/// `String.prototype.trim`: JS white space includes U+FEFF.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `Array.prototype.join(sep)`: null and undefined elements are empty.
pub fn join(items: &[Value], sep: &str) -> String {
    items
        .iter()
        .map(|x| {
            if x.is_null() || is_undefined(x) {
                String::new()
            } else {
                to_string(x)
            }
        })
        .collect::<Vec<_>>()
        .join(sep)
}

/// `x.length` of an array or a string (UTF-16 units); anything else has none.
pub fn length(v: &Value) -> Option<usize> {
    match v {
        Value::Array(a) => Some(a.len()),
        Value::String(s) => Some(s.encode_utf16().count()),
        _ => None,
    }
}

/// `mime.split("/")[1] || mime`.
pub fn image_format(mime: &str) -> String {
    match mime.split('/').nth(1) {
        Some(part) if !part.is_empty() => part.to_owned(),
        _ => mime.to_owned(),
    }
}

/// `crypto.randomUUID()` / uuid `v4()` as the pinned shim draws them: 16 bytes of
/// `Math.random() * 256` from the shared crate's single stream, version and variant bits set.
pub fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    for x in &mut b {
        *x = (rng::random() * 256.0).floor() as u8;
    }
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// `new Date().toISOString()` at the pinned clock.
pub fn now_iso() -> String {
    let ms = rng::now_ms() as i64;
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s, milli) = (
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000,
    );
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{milli:03}Z")
}

/// Turns the `nameMap` Map of `normalizeKiroToolSpecs` into the reverse `_toolNameMap`
/// (`sanitized -> original` for every renamed tool), or `None` when no tool was renamed.
pub fn restored_tool_names(name_map: &Value) -> Option<Value> {
    let pairs = name_map.get("$map").and_then(Value::as_array)?;
    let mut out = Vec::new();
    for pair in pairs {
        let (Some(original), Some(sanitized)) = (pair.get(0), pair.get(1)) else {
            continue;
        };
        if !strict_eq(original, sanitized) {
            // `Map.set` on a key already present keeps its position and replaces the value.
            match out
                .iter_mut()
                .find(|p: &&mut Value| p.get(0) == Some(sanitized))
            {
                Some(p) => *p = json!([sanitized, original]),
                None => out.push(json!([sanitized, original])),
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(json!({ "$map": out }))
    }
}
