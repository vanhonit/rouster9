//! JavaScript value semantics the ported code relies on. `serde_json::Value` with
//! `preserve_order` is the JS value: an object keeps insertion order, like a JS object.

use serde_json::{Map, Value, json};

/// The marker for a JS `undefined` (an argument that was passed, or an array element).
pub fn undefined() -> Value {
    json!({ "$undefined": true })
}

pub fn to_int32(v: &Value) -> i32 {
    let n = match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        _ => 0.0,
    };
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    let u = n.trunc().rem_euclid(4_294_967_296.0);
    if u >= 2_147_483_648.0 {
        (u - 4_294_967_296.0) as i32
    } else {
        u as i32
    }
}

pub fn to_string_radix36(x: f64) -> String {
    let digit = (x * 36.0).round() as u64;
    if (1..=35).contains(&digit) {
        let c = if digit < 10 {
            (b'0' + digit as u8) as char
        } else {
            (b'a' + digit as u8 - 10) as char
        };
        return format!("0.{c}");
    }
    format!("0.{:x}", digit)
}

pub fn is_undefined(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == 1 && o.get("$undefined") == Some(&Value::Bool(true)))
}

/// A missing property and an explicit `undefined` read the same through `x?.y` / `x.y`.
pub fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    match v {
        Value::Object(o) => o.get(key).unwrap_or(&Value::Null),
        _ => &Value::Null,
    }
}

/// A property read that is bound or compared as JS sees it: a missing key is `undefined` (the
/// marker), not `null` — `node:sqlite` refuses `undefined` where it binds `null` as NULL.
pub fn get_undefined(v: &Value, key: &str) -> Value {
    match v {
        Value::Object(o) => o.get(key).cloned().unwrap_or_else(undefined),
        _ => undefined(),
    }
}

/// JS truthiness.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) => true, // [] is truthy
        // `undefined` is falsy; every other object ({} included) is truthy.
        Value::Object(_) => !is_undefined(v),
    }
}

/// `typeof v === "object" && v !== null`: true for arrays too, as in JS.
pub fn is_object(v: &Value) -> bool {
    matches!(v, Value::Object(_) | Value::Array(_)) && !is_undefined(v)
}

/// `Object.hasOwn(o, k)` / `k in o` for own properties.
pub fn has_own(v: &Value, key: &str) -> bool {
    v.as_object().is_some_and(|o| o.contains_key(key))
}

/// The own enumerable string-keyed properties of a value in the order JS lists them
/// (`Object.keys` / `Object.entries`, a `for...in`, a spread, `JSON.stringify`): array-index
/// keys first, ascending (the canonical numeric strings of 0..=2^32-2, so `{"b":1,"2":2,"1":3}`
/// lists `1`, `2`, `b`), then the other string keys in creation order. An object's values are
/// its own; a string's and an array's are their indices (`Object.entries("ab")` is
/// `[["0","a"],["1","b"]]`, `Object.keys([7])` is `["0"]`). A number, a boolean, `null` and
/// `undefined` have none.
fn own_enum_properties(v: &Value) -> Vec<(String, Value)> {
    let properties: Vec<(String, Value)> = match v {
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        // A JS string's indexed properties are its UTF-16 code units; char indices stand in
        // (they differ only for characters outside the Basic Multilingual Plane).
        Value::String(s) => s
            .chars()
            .enumerate()
            .map(|(i, c)| (i.to_string(), Value::String(c.to_string())))
            .collect(),
        _ => Vec::new(),
    };
    in_js_order(properties)
}

/// The array index a property key names, when it is a canonical numeric string of 0..=2^32-2
/// ("0", "17"; not "01", "-1", "1.5", "1e3", "4294967295").
fn array_index(key: &str) -> Option<u64> {
    let bytes = key.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 10
        || !bytes.iter().all(u8::is_ascii_digit)
        || (bytes.len() > 1 && bytes[0] == b'0')
    {
        return None;
    }
    key.parse::<u64>().ok().filter(|n| *n <= 4_294_967_294)
}

/// A value as `JSON.stringify` prints it: JS property order, `undefined` handled as it is
/// (dropped inside an object, null inside an array; a lone `undefined` is null here — the
/// caller's `x ?? null`).
pub fn to_json_text(v: &Value) -> String {
    serde_json::to_string(&normalize(v)).unwrap_or_else(|_| "null".into())
}

/// `{ ...a, ...b }`: keys of `a` in order, then keys of `b`; a key already present keeps its
/// position and takes `b`'s value. A key whose value is `undefined` in `b` still overwrites.
pub fn spread(base: &Value, over: &Value) -> Value {
    let mut out: Map<String, Value> = own_enum_properties(base).into_iter().collect();
    for (k, v) in own_enum_properties(over) {
        out.insert(k, v);
    }
    Value::Object(out)
}

/// `delete o[k]`: returns whether the key was present.
pub fn delete(v: &mut Value, key: &str) -> bool {
    match v {
        Value::Object(o) => o.shift_remove(key).is_some(),
        _ => false,
    }
}

/// A `TypeError` with the message V8 gives.
fn type_error(message: String) -> crate::error::Error {
    crate::error::Error::named("TypeError", message, Value::Object(Map::new()))
}

/// `delete base[key]` in the strict mode an ES module runs in, with the error it throws. An
/// object's property is configurable: it is removed. An array index leaves a hole (`[1, 2]`
/// prints `[null, 2]` after `delete a[0]`), an index past the end changes nothing. `length`
/// and the indices of a string, and `length` of an array, are not configurable: deleting one
/// throws `TypeError: Cannot delete property '<key>' of [object String]` / `of [object
/// Array]`. `null` and `undefined` throw `Cannot convert undefined or null to object`. A
/// number or a boolean has no property to delete. The result is the value of the expression.
pub fn delete_strict(
    base: &mut Value,
    key: &str,
) -> std::result::Result<bool, crate::error::Error> {
    let not_an_object = || type_error("Cannot convert undefined or null to object".to_string());
    match base {
        Value::Null => Err(not_an_object()),
        Value::Object(_) if is_undefined(base) => Err(not_an_object()),
        Value::Object(o) => Ok(o.shift_remove(key).is_some()),
        Value::Array(a) => {
            if key == "length" {
                return Err(type_error(
                    "Cannot delete property 'length' of [object Array]".to_string(),
                ));
            }
            match array_index(key) {
                Some(i) if (i as usize) < a.len() => {
                    a[i as usize] = undefined();
                    Ok(true)
                }
                _ => Ok(true),
            }
        }
        Value::String(s) => {
            // A JS string is indexed by UTF-16 code units.
            let units = s.encode_utf16().count();
            if key == "length" || array_index(key).is_some_and(|i| (i as usize) < units) {
                Err(type_error(format!(
                    "Cannot delete property '{key}' of [object String]"
                )))
            } else {
                Ok(true)
            }
        }
        Value::Number(_) | Value::Bool(_) => Ok(true),
    }
}

/// `const { k0, k1, ...rest } = source` in the strict mode of an ES module: the named
/// properties (the `undefined` marker when missing) and `rest`, a fresh object with the other
/// own enumerable properties in JS order. `null` and `undefined` throw `Cannot destructure
/// property 'k0' of 'source' as it is null.` (`source` is the expression as written); a number
/// or a boolean has no properties, and a string spreads its indices into `rest`
/// (`const { a, ...rest } = "ab"` gives `{"0":"a","1":"b"}`).
pub fn destructure(
    source: &str,
    v: &Value,
    keys: &[&str],
) -> std::result::Result<(Vec<Value>, Value), crate::error::Error> {
    if v.is_null() || is_undefined(v) {
        let what = if v.is_null() { "null" } else { "undefined" };
        let first = keys.first().copied().unwrap_or_default();
        return Err(type_error(format!(
            "Cannot destructure property '{first}' of '{source}' as it is {what}."
        )));
    }
    let mut rest = spread(&json!({}), v);
    let mut named = Vec::with_capacity(keys.len());
    for key in keys {
        named.push(get_undefined(v, key));
        delete(&mut rest, key);
    }
    Ok((named, rest))
}

/// `for (const x of source)` and `[...source]`: the elements in order. An array gives its
/// elements, a string its characters (a surrogate pair stays one character), anything else
/// throws `TypeError: source is not iterable` (`source` is the expression as written).
pub fn for_of(source: &str, v: &Value) -> std::result::Result<Vec<Value>, crate::error::Error> {
    match v {
        Value::Array(a) => Ok(a.clone()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        _ => Err(type_error(format!("{source} is not iterable"))),
    }
}

/// `for (const x of v)` where the iterated expression is not a plain name (`data.x || []`):
/// the TypeError names the type of the value — `object is not iterable (cannot read property
/// Symbol(Symbol.iterator))`, `number 5 is not iterable (...)`, `boolean true is not iterable
/// (...)`.
pub fn for_of_value(v: &Value) -> std::result::Result<Vec<Value>, crate::error::Error> {
    let not_iterable = |what: String| {
        type_error(format!(
            "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
        ))
    };
    match v {
        Value::Array(a) => Ok(a.clone()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        Value::Number(n) => Err(not_iterable(format!(
            "number {}",
            number_to_string(n.as_f64().unwrap_or(f64::NAN))
        ))),
        Value::Bool(b) => Err(not_iterable(format!("boolean {b}"))),
        _ => Err(not_iterable("object".to_string())),
    }
}

/// `o[k] = v` (keeps an existing key's position).
pub fn set(v: &mut Value, key: &str, value: Value) {
    if let Value::Object(o) = v {
        o.insert(key.into(), value);
    }
}

/// `Object.keys(o)`.
pub fn keys(v: &Value) -> Vec<String> {
    own_enum_properties(v).into_iter().map(|(k, _)| k).collect()
}

/// `Object.entries(o)`.
pub fn entries(v: &Value) -> Vec<(String, Value)> {
    own_enum_properties(v)
}

/// `Array.isArray(v)`.
pub fn is_array(v: &Value) -> bool {
    v.is_array()
}

/// `JSON.stringify(v)`: `undefined` and a function become the string "undefined" at the top
/// level; inside an object an `undefined` value drops its key, inside an array it is `null`.
/// Numbers are written as JS writes them: an integral double has no fraction (`20`, not `20.0`).
pub fn stringify(v: &Value) -> String {
    match v {
        Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
        other => {
            let mut out = String::new();
            write_json(&normalize(other), &mut out);
            out
        }
    }
}

/// The JSON text of a normalised value, number formatting apart what serde_json writes.
fn write_json(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match n.as_f64() {
            Some(f) => out.push_str(&number_to_string(f)),
            None => out.push_str(&n.to_string()),
        },
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(properties) => {
            out.push('{');
            for (index, (key, value)) in properties.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_json(value, out);
            }
            out.push('}');
        }
    }
}

fn normalize(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|x| {
                    if is_undefined(x) {
                        Value::Null
                    } else {
                        normalize(x)
                    }
                })
                .collect(),
        ),
        Value::Object(o) if o.len() == 1 && o.get("$undefined") == Some(&Value::Bool(true)) => {
            Value::Null
        }
        Value::Object(o) => Value::Object(
            in_js_order(
                o.iter()
                    .filter(|(_, v)| !is_undefined(v))
                    .map(|(k, v)| (k.clone(), normalize(v)))
                    .collect(),
            )
            .into_iter()
            .collect(),
        ),
        other => other.clone(),
    }
}

/// Key-value pairs in JS property order: array-index keys ascending, then the rest as given.
fn in_js_order(mut properties: Vec<(String, Value)>) -> Vec<(String, Value)> {
    properties.sort_by_key(|(k, _)| array_index(k).unwrap_or(u64::MAX));
    properties
}

/// `JSON.parse(s)`.
pub fn parse(s: &str) -> Option<Value> {
    serde_json::from_str(s).ok()
}

/// Number formatting as JS does it (`String(n)`, `${n}`): the shortest round-trip digits, no
/// trailing `.0`, fixed notation for 1e-6 <= |n| < 1e21, else `d.ddde+xx` / `d.ddde-xx`.
pub fn number_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if n == 0.0 {
        return "0".into();
    }
    // Rust's LowerExp prints the shortest round-trip mantissa; take its decimal exponent.
    let exp_form = format!("{:e}", n);
    let e: i32 = exp_form[exp_form.find('e').unwrap_or(0) + 1..]
        .parse()
        .unwrap_or(0);
    if (-6..21).contains(&e) {
        // Fixed notation from the digits: `{}` switches to exponent form below 1e-5, so
        // place the decimal point by hand.
        return fixed_from_exp(&exp_form, e);
    }
    let (mantissa, _) = exp_form.split_once('e').unwrap_or((&exp_form, "0"));
    // JS pads a positive exponent to two digits (`1e+21`) and never a negative one (`1e-7`).
    match (e < 0, e.abs()) {
        (false, a) if a < 10 => format!("{mantissa}e+0{a}"),
        (false, a) => format!("{mantissa}e+{a}"),
        (true, a) => format!("{mantissa}e-{a}"),
    }
}

/// `d.dddd` + exponent → the plain decimal JS prints (no exponent, no trailing `.0`).
fn fixed_from_exp(exp_form: &str, e: i32) -> String {
    let (mantissa, _) = exp_form.split_once('e').unwrap_or((exp_form, "0"));
    let neg = mantissa.starts_with('-');
    let digits: String = mantissa
        .trim_start_matches('-')
        .chars()
        .filter(|c| *c != '.')
        .collect();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    let point = e + 1; // digits before the decimal point
    if point <= 0 {
        out.push_str("0.");
        for _ in 0..(-point) {
            out.push('0');
        }
        out.push_str(&digits);
    } else if (point as usize) >= digits.len() {
        out.push_str(&digits);
        for _ in 0..(point as usize - digits.len()) {
            out.push('0');
        }
    } else {
        out.push_str(&digits[..point as usize]);
        out.push('.');
        out.push_str(&digits[point as usize..]);
    }
    out
}

/// `Number(v)`: the number JS uses where a number is needed (`-`, `<`, `Math.max`, a bit
/// shift). `undefined` and a non-numeric string are NaN, `null` is 0, a boolean is 0 or 1, a
/// string is the trimmed literal it holds (decimal, `Infinity`, `0x` / `0o` / `0b`; `""` is
/// 0), an array is the number of its elements joined with commas (`Number([])` is 0,
/// `Number([5])` is 5, `Number([1, 2])` is NaN), and any other object is NaN.
pub fn to_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_number(s),
        Value::Array(_) => parse_number(&to_string(v)),
        Value::Object(_) => f64::NAN,
    }
}

/// The number a string holds, as `Number("...")` reads it (`StringToNumber`).
fn parse_number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let (sign, body) = match t.as_bytes()[0] {
        b'+' => (1.0, &t[1..]),
        b'-' => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = body.strip_prefix(prefix) {
            return match i128::from_str_radix(digits, radix) {
                Ok(n) => sign * n as f64,
                Err(_) => f64::NAN,
            };
        }
    }
    // Rust also reads "inf" and "nan"; JS has only the decimal literal and its exponent.
    let lower = body.to_ascii_lowercase();
    if lower.contains('i') || lower.contains('n') {
        return f64::NAN;
    }
    sign * body.parse::<f64>().unwrap_or(f64::NAN)
}

/// `String(v)`, a template literal's `${v}`.
pub fn to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        // `Array.prototype.toString` is `join(",")`, and a null / undefined element is "".
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if is_undefined(x) || x.is_null() {
                    String::new()
                } else {
                    to_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) if is_undefined(v) => "undefined".into(),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// The JS `Date.prototype.toISOString()` of a UTC millisecond timestamp.
pub fn iso_string(ms_since_epoch: i64) -> String {
    let secs = ms_since_epoch.div_euclid(1000);
    let ms = ms_since_epoch.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// `new Date(ms)` → `{ year, monthIndex (0-11), day, hours, minutes, seconds }` in UTC.
pub fn utc_parts(ms_since_epoch: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms_since_epoch.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (
        y,
        m - 1,
        d,
        (tod / 3600) as u32,
        ((tod % 3600) / 60) as u32,
        (tod % 60) as u32,
    )
}

/// Days since 1970-01-01 → (year, month 1-12, day 1-31). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `new Date(x).getTime()` for an ISO string (`NaN` for anything else: the ported code only
/// ever parses ISO strings produced by `toISOString`).
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 24
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'.'
        || b[23] != b'Z'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, se, ms) = (num(11..13)?, num(14..16)?, num(17..19)?, num(20..23)?);
    if !(1..=12).contains(&mo) {
        return None;
    }
    let days = days_from_civil(y, mo as u32, d as u32);
    Some(days * 86_400_000 + (h * 3600 + mi * 60 + se) * 1000 + ms)
}

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `new Date(ms)` → `{ year, monthIndex (0-11), day, hours, minutes, seconds }` in the local
/// time zone: the original's `getFullYear()`, `getHours()`, ... read it from the operating
/// system (`TZ`, `/etc/localtime`), as `chrono::Local` does.
pub fn local_parts(ms_since_epoch: i64) -> (i64, u32, u32, u32, u32, u32) {
    use chrono::{Datelike, TimeZone, Timelike};
    match chrono::Local.timestamp_millis_opt(ms_since_epoch).single() {
        Some(local) => (
            local.year() as i64,
            local.month() - 1,
            local.day(),
            local.hour(),
            local.minute(),
            local.second(),
        ),
        None => utc_parts(ms_since_epoch),
    }
}

/// `getDay()` of a local instant: 0 is Sunday.
pub fn local_weekday(ms_since_epoch: i64) -> u32 {
    use chrono::{Datelike, TimeZone};
    chrono::Local
        .timestamp_millis_opt(ms_since_epoch)
        .single()
        .map(|local| local.weekday().num_days_from_sunday())
        // 1970-01-01 was a Thursday.
        .unwrap_or_else(|| ((ms_since_epoch.div_euclid(86_400_000) + 4).rem_euclid(7)) as u32)
}

/// `new Date(year, monthIndex, day, hours, minutes, seconds)` (a local time) → the instant:
/// `d.setHours(0, 0, 0, 0)` is the start of the local day. Of a local time that exists twice
/// (the hour at the end of a summer time) the first is taken.
pub fn local_ms(year: i64, month_index: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    use chrono::TimeZone;
    let date = chrono::NaiveDate::from_ymd_opt(year as i32, month_index + 1, day);
    let time = chrono::NaiveTime::from_hms_opt(hour, minute, second);
    if let (Some(date), Some(time)) = (date, time) {
        let local = chrono::Local.from_local_datetime(&date.and_time(time));
        if let Some(instant) = local.earliest().or_else(|| local.latest()) {
            return instant.timestamp_millis();
        }
    }
    let within_day = (hour as i64 * 3600 + minute as i64 * 60 + second as i64) * 1000;
    days_from_civil(year, month_index + 1, day) * 86_400_000 + within_day
}

/// The local zone's offset from UTC in seconds at `ms_since_epoch`: what the application passes
/// as `utc_offset_secs`, so a backup folder's timestamp reads the local wall clock as
/// `timestampSlug` does.
pub fn local_utc_offset_secs(ms_since_epoch: i64) -> i64 {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms_since_epoch)
        .single()
        .map(|local| local.offset().local_minus_utc() as i64)
        .unwrap_or(0)
}

/// The local midnight of a day counted from 1970-01-01: `new Date(year, monthIndex, day)` of a
/// date that `setDate` moved out of its month.
pub fn local_ms_of_days(days_since_epoch: i64) -> i64 {
    let (year, month, day) = civil_from_days(days_since_epoch);
    local_ms(year, month - 1, day, 0, 0, 0)
}

/// A JS number as a `Value`: an integral double that fits is an integer, as JSON and the trace
/// print it; `NaN` and the infinities are `null`, what `JSON.stringify` makes of them.
pub fn number(n: f64) -> Value {
    if n.is_nan() || n.is_infinite() {
        Value::Null
    } else if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

/// `parseInt(text, 10)`: leading whitespace, an optional sign, then the digits; `NaN` without a
/// digit.
pub fn parse_int(text: &str) -> f64 {
    let trimmed = trim(text);
    let (sign, rest) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        _ => (1.0, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    sign * digits.parse::<f64>().unwrap_or(f64::NAN)
}

/// `String.prototype.trim()` (ECMAScript WhiteSpace + LineTerminator).
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '\u{0009}'
                | '\u{000A}'
                | '\u{000B}'
                | '\u{000C}'
                | '\u{000D}'
                | '\u{0020}'
                | '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'
                ..='\u{200A}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202F}'
                    | '\u{205F}'
                    | '\u{3000}'
                    | '\u{FEFF}'
        )
    })
}

/// `s.toLowerCase()` (full Unicode).
pub fn to_lower(s: &str) -> String {
    s.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    // node -e 'const a={x:1,y:2},b={y:3,z:4};console.log(JSON.stringify({...a,...b}), JSON.stringify({...a,...{y:undefined}}))'
    // => {"x":1,"y":3,"z":4} {"x":1}
    #[test]
    fn spread_keeps_key_positions() {
        let a = json!({"x":1,"y":2});
        let b = json!({"y":3,"z":4});
        assert_eq!(stringify(&spread(&a, &b)), r#"{"x":1,"y":3,"z":4}"#);
        let u = json!({"y": undefined()});
        assert_eq!(stringify(&spread(&a, &u)), r#"{"x":1}"#);
        assert!(has_own(&spread(&a, &u), "y"));
    }

    // node -e 'const d = new Date(1796916140446);
    //   console.log(new Date(0).toISOString(), d.toISOString(), Date.parse("2026-12-10T15:09:00.044Z"))'
    #[test]
    fn iso_dates() {
        assert_eq!(iso_string(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_string(1_796_915_340_044), "2026-12-10T15:09:00.044Z");
        assert_eq!(
            parse_iso_ms("2026-12-10T15:09:00.044Z"),
            Some(1_796_915_340_044)
        );
        assert_eq!(utc_parts(0), (1970, 0, 1, 0, 0, 0));
    }

    // node -e 'console.log([3.0, 0.1+0.2, 1e21, -5, 1e-7, 1.5e-7, 0, 123456789012345680000,
    //   1e-6, 0.0000012, 123.456, 1e20, 1.5e21].map(String).join(" "))'
    // => 3 0.30000000000000004 1e+21 -5 1e-7 1.5e-7 0 123456789012345680000
    //    0.000001 0.0000012 123.456 100000000000000000000 1.5e+21
    #[test]
    fn numbers_print_like_js() {
        assert_eq!(number_to_string(3.0), "3");
        assert_eq!(number_to_string(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(number_to_string(1e21), "1e+21");
        assert_eq!(number_to_string(-5.0), "-5");
        assert_eq!(number_to_string(1e-7), "1e-7");
        assert_eq!(number_to_string(1.5e-7), "1.5e-7");
        assert_eq!(number_to_string(0.0), "0");
        assert_eq!(
            number_to_string(123456789012345680000.0),
            "123456789012345680000"
        );
        assert_eq!(number_to_string(1e-6), "0.000001");
        assert_eq!(number_to_string(0.0000012), "0.0000012");
        assert_eq!(number_to_string(123.456), "123.456");
        assert_eq!(number_to_string(1e20), "100000000000000000000");
        assert_eq!(number_to_string(1.5e21), "1.5e+21");
        assert_eq!(number_to_string(-1.5e-7), "-1.5e-7");
    }
    // node -e 'const o={b:1,"2":2,"1":3,"01":4,"4294967295":5,a:6}; o["0"]=7;
    //   console.log(JSON.stringify(o), JSON.stringify(Object.entries(o)), JSON.stringify({...o, b:9}))'
    //   => {"0":7,"1":3,"2":2,"b":1,"01":4,"4294967295":5,"a":6}
    //      [["0",7],["1",3],["2",2],["b",1],["01",4],["4294967295",5],["a",6]]
    //      {"0":7,"1":3,"2":2,"b":9,"01":4,"4294967295":5,"a":6}
    #[test]
    fn property_order_is_js_order() {
        let v = json!({"b": 1, "2": 2, "1": 3, "01": 4, "4294967295": 5, "a": 6, "0": 7});
        assert_eq!(
            to_json_text(&v),
            r#"{"0":7,"1":3,"2":2,"b":1,"01":4,"4294967295":5,"a":6}"#
        );
        assert_eq!(
            to_json_text(&Value::Array(
                entries(&v)
                    .into_iter()
                    .map(|(k, v)| json!([k, v]))
                    .collect()
            )),
            r#"[["0",7],["1",3],["2",2],["b",1],["01",4],["4294967295",5],["a",6]]"#
        );
        let over = json!({"b": 9});
        assert_eq!(
            to_json_text(&spread(&v, &over)),
            r#"{"0":7,"1":3,"2":2,"b":9,"01":4,"4294967295":5,"a":6}"#
        );
        // strings and arrays have their indices as properties; a number has none
        assert_eq!(keys(&json!("ab")), vec!["0".to_string(), "1".to_string()]);
        assert_eq!(
            to_json_text(&Value::Array(
                entries(&json!([7, 8]))
                    .into_iter()
                    .map(|(k, v)| json!([k, v]))
                    .collect()
            )),
            r#"[["0",7],["1",8]]"#
        );
        assert!(keys(&json!(5)).is_empty());
    }
    // node -e 'const a=[undefined,null,true,false,"", " 5 ", "abc", "0x1A", [], [5], [[5]], [1,2], [null,undefined], {}, "-0",
    //   "Infinity", "-Infinity", "1e3", ".5", "5.", "+7", "0b101", "0o17", "0x", "  ", "1_000", "inf"];
    //   console.log(a.map(x => { try { return String(Number(x)) } catch (e) { return "THROW " + e.name } }).join("|"))'
    //   => NaN|0|1|0|0|5|NaN|26|0|5|5|NaN|0|NaN|0|Infinity|-Infinity|1000|0.5|5|7|5|15|NaN|0|NaN|NaN
    #[test]
    fn to_number_is_js_number() {
        let cases: Vec<(Value, &str)> = vec![
            (undefined(), "NaN"),
            (json!(null), "0"),
            (json!(true), "1"),
            (json!(false), "0"),
            (json!(""), "0"),
            (json!(" 5 "), "5"),
            (json!("abc"), "NaN"),
            (json!("0x1A"), "26"),
            (json!([]), "0"),
            (json!([5]), "5"),
            (json!([[5]]), "5"),
            (json!([1, 2]), "NaN"),
            (json!([null, undefined()]), "NaN"),
            (json!({}), "NaN"),
            (json!("-0"), "0"),
            (json!("Infinity"), "Infinity"),
            (json!("-Infinity"), "-Infinity"),
            (json!("1e3"), "1000"),
            (json!(".5"), "0.5"),
            (json!("5."), "5"),
            (json!("+7"), "7"),
            (json!("0b101"), "5"),
            (json!("0o17"), "15"),
            (json!("0x"), "NaN"),
            (json!("  "), "0"),
            (json!("1_000"), "NaN"),
            (json!("inf"), "NaN"),
        ];
        for (v, expected) in cases {
            let n = to_number(&v);
            assert_eq!(number_to_string(n), expected, "Number({v})");
            if expected == "NaN" {
                assert!(n.is_nan(), "Number({v})");
            }
        }
        assert_eq!(to_number(&json!(25)), 25.0);
        assert_eq!(to_number(&json!(2.5)), 2.5);
    }

    // node -e 'const a=[[], [5], [[5], 6], [1, null, undefined, "x"], {}, undefined, null, 1e21, -0];
    //   console.log(a.map(x => String(x)).join("|"))'
    //   => |5|5,6|1,,,x|[object Object]|undefined|null|1e+21|0
    #[test]
    fn to_string_is_js_string() {
        let cases: Vec<(Value, &str)> = vec![
            (json!([]), ""),
            (json!([5]), "5"),
            (json!([[5], 6]), "5,6"),
            (json!([1, null, undefined(), "x"]), "1,,,x"),
            (json!({}), "[object Object]"),
            (undefined(), "undefined"),
            (json!(null), "null"),
            (json!(1e21), "1e+21"),
            (json!(-0.0), "0"),
        ];
        for (v, expected) in cases {
            assert_eq!(to_string(&v), expected);
        }
    }
    // node --input-type=module -e '
    //   const t = (label, f) => {
    //     try { console.log(label, "=>", String(f())) } catch (e) { console.log(label, "THROW", e.name + ": " + e.message) }
    //   };
    //   t(`delete "ab"["0"]`, () => delete "ab"["0"]); t(`delete "ab".length`, () => delete "ab".length);
    //   t(`delete "ab"["x"]`, () => delete "ab"["x"]); t(`delete (5)["m"]`, () => delete (5)["m"]);
    //   t(`delete null["m"]`, () => delete null["m"]); t(`delete undefined["m"]`, () => delete undefined["m"]);
    //   t("delete [1].length", () => delete [1].length);
    //   t("delete a[0]", () => { const a = [1, 2]; const r = delete a[0]; return r + " " + JSON.stringify(a) + " " + (0 in a) });
    //   t("delete a[5]", () => delete [1][5]); t("delete ({m:1}).m", () => delete ({ m: 1 }).m);'
    //   => delete "ab"["0"] THROW TypeError: Cannot delete property '0' of [object String]
    //      delete "ab".length THROW TypeError: Cannot delete property 'length' of [object String]
    //      delete "ab"["x"] => true     delete (5)["m"] => true
    //      delete null["m"] THROW TypeError: Cannot convert undefined or null to object
    //      delete undefined["m"] THROW TypeError: Cannot convert undefined or null to object
    //      delete [1].length THROW TypeError: Cannot delete property 'length' of [object Array]
    //      delete a[0] => true [null,2] false     delete a[5] => true     delete ({m:1}).m => true
    #[test]
    fn delete_strict_is_js_delete() {
        let run = |base: Value, key: &str| {
            let mut base = base;
            match delete_strict(&mut base, key) {
                Ok(_) => format!("=> {}", to_json_text(&base)),
                Err(e) => format!("THROW {}: {}", e.name().unwrap_or("Error"), e.message()),
            }
        };
        assert_eq!(
            run(json!("ab"), "0"),
            r#"THROW TypeError: Cannot delete property '0' of [object String]"#
        );
        assert_eq!(
            run(json!("ab"), "length"),
            r#"THROW TypeError: Cannot delete property 'length' of [object String]"#
        );
        assert_eq!(run(json!("ab"), "x"), r#"=> "ab""#);
        assert_eq!(run(json!(5), "m"), "=> 5");
        assert_eq!(
            run(json!(null), "m"),
            "THROW TypeError: Cannot convert undefined or null to object"
        );
        assert_eq!(
            run(undefined(), "m"),
            "THROW TypeError: Cannot convert undefined or null to object"
        );
        assert_eq!(
            run(json!([1]), "length"),
            r#"THROW TypeError: Cannot delete property 'length' of [object Array]"#
        );
        assert_eq!(run(json!([1, 2]), "0"), "=> [null,2]");
        assert_eq!(run(json!([1]), "5"), "=> [1]");
        assert_eq!(run(json!({"m": 1}), "m"), "=> {}");
        assert_eq!(
            run(json!({"a": 1, "m": 2, "z": 3}), "m"),
            r#"=> {"a":1,"z":3}"#
        );
    }
    // node --input-type=module -e '
    //   const t = (label, f) => {
    //     try { console.log(label, "=>", JSON.stringify(f())) } catch (e) {
    //       console.log(label, "THROW", e.name + ": " + e.message)
    //     }
    //   };
    //   const d = (v) => {
    //     const { a, b, ...rest } = v;
    //     return { a: a === undefined ? "<undef>" : a, b: b === undefined ? "<undef>" : b, rest };
    //   };
    //   t("null", () => d(null)); t("undefined", () => d(undefined)); t("5", () => d(5)); t("true", () => d(true));
    //   t(`"ab"`, () => d("ab")); t("[7,8]", () => d([7, 8])); t(`{"0":9}`, () => d({ a: 1, z: 2, "0": 9 }));
    //   const payload = { nodes: { a: 1 }, num: 5, flag: true, str: "ab" };
    //   t("{}", () => { for (const c of payload.nodes) {} }); t("5", () => { for (const c of payload.num) {} });
    //   t("true", () => { for (const c of payload.flag) {} }); t(`"ab"`, () => [...payload.str]);'
    //   => null THROW TypeError: Cannot destructure property 'a' of 'v' as it is null.
    //      undefined THROW TypeError: Cannot destructure property 'a' of 'v' as it is undefined.
    //      5 => {"a":"<undef>","b":"<undef>","rest":{}}      true => {"a":"<undef>","b":"<undef>","rest":{}}
    //      "ab" => {"a":"<undef>","b":"<undef>","rest":{"0":"a","1":"b"}}
    //      [7,8] => {"a":"<undef>","b":"<undef>","rest":{"0":7,"1":8}}
    //      {"0":9} => {"a":1,"b":"<undef>","rest":{"0":9,"z":2}}
    //      {} THROW TypeError: payload.nodes is not iterable     5 THROW TypeError: payload.num is not iterable
    //      true THROW TypeError: payload.flag is not iterable    "ab" => ["a","b"]
    #[test]
    fn destructure_and_for_of_are_js() {
        let show = |v: Value| match destructure("v", &v, &["a", "b"]) {
            Ok((named, rest)) => {
                let undef = |x: &Value| {
                    if is_undefined(x) {
                        json!("<undef>")
                    } else {
                        x.clone()
                    }
                };
                format!(
                    "=> {}",
                    to_json_text(
                        &json!({ "a": undef(&named[0]), "b": undef(&named[1]), "rest": rest })
                    )
                )
            }
            Err(e) => format!("THROW {}: {}", e.name().unwrap_or("Error"), e.message()),
        };
        assert_eq!(
            show(json!(null)),
            "THROW TypeError: Cannot destructure property 'a' of 'v' as it is null."
        );
        assert_eq!(
            show(undefined()),
            "THROW TypeError: Cannot destructure property 'a' of 'v' as it is undefined."
        );
        assert_eq!(
            show(json!(5)),
            r#"=> {"a":"<undef>","b":"<undef>","rest":{}}"#
        );
        assert_eq!(
            show(json!(true)),
            r#"=> {"a":"<undef>","b":"<undef>","rest":{}}"#
        );
        assert_eq!(
            show(json!("ab")),
            r#"=> {"a":"<undef>","b":"<undef>","rest":{"0":"a","1":"b"}}"#
        );
        assert_eq!(
            show(json!([7, 8])),
            r#"=> {"a":"<undef>","b":"<undef>","rest":{"0":7,"1":8}}"#
        );
        assert_eq!(
            show(json!({"a": 1, "z": 2, "0": 9})),
            r#"=> {"a":1,"b":"<undef>","rest":{"0":9,"z":2}}"#
        );
        assert!(is_undefined(
            &destructure("v", &json!({}), &["a"]).unwrap().0[0]
        ));

        let iter = |source: &str, v: Value| match for_of(source, &v) {
            Ok(items) => format!("=> {}", to_json_text(&Value::Array(items))),
            Err(e) => format!("THROW {}: {}", e.name().unwrap_or("Error"), e.message()),
        };
        assert_eq!(
            iter("payload.nodes", json!({})),
            "THROW TypeError: payload.nodes is not iterable"
        );
        assert_eq!(
            iter("payload.num", json!(5)),
            "THROW TypeError: payload.num is not iterable"
        );
        assert_eq!(
            iter("payload.flag", json!(true)),
            "THROW TypeError: payload.flag is not iterable"
        );
        assert_eq!(iter("payload.str", json!("ab")), r#"=> ["a","b"]"#);
        assert_eq!(iter("xs", json!([1, null])), r#"=> [1,null]"#);

        // node --input-type=module -e 'const data = { x: { a: 1 } };
        //   try { for (const m of data.x || []) {} } catch (e) { console.log(e.name + ": " + e.message) }'
        //   => TypeError: object is not iterable (cannot read property Symbol(Symbol.iterator))
        //   (x: 5 => `number 5 is not iterable (...)`; x: true => `boolean true is not iterable (...)`)
        let value_iter = |v: Value| match for_of_value(&v) {
            Ok(items) => format!("=> {}", to_json_text(&Value::Array(items))),
            Err(e) => format!("THROW {}: {}", e.name().unwrap_or("Error"), e.message()),
        };
        assert_eq!(
            value_iter(json!({})),
            "THROW TypeError: object is not iterable (cannot read property Symbol(Symbol.iterator))"
        );
        assert_eq!(
            value_iter(json!(5)),
            "THROW TypeError: number 5 is not iterable (cannot read property Symbol(Symbol.iterator))"
        );
        assert_eq!(
            value_iter(json!(true)),
            "THROW TypeError: boolean true is not iterable (cannot read property Symbol(Symbol.iterator))"
        );
        assert_eq!(value_iter(json!("ab")), r#"=> ["a","b"]"#);
    }
}

#[cfg(test)]
mod local_time_tests {
    use super::*;

    #[test]
    fn stringify_writes_integral_doubles_without_a_fraction() {
        assert_eq!(
            stringify(&json!({ "a": 20.0, "b": [1.5, 0.0, -0.0, 10000000000000000000000.0] })),
            r#"{"a":20,"b":[1.5,0,0,1e+22]}"#
        );
        assert_eq!(
            stringify(&json!({ "a": 7, "b": "x\"y" })),
            r#"{"a":7,"b":"x\"y"}"#
        );
        assert_eq!(stringify(&json!([undefined(), 1])), r#"[null,1]"#);
        assert_eq!(
            stringify(&json!({ "a": undefined(), "b": 1 })),
            r#"{"b":1}"#
        );
    }

    #[test]
    fn parse_int_reads_the_leading_digits_in_radix_ten() {
        assert_eq!(parse_int("42"), 42.0);
        assert_eq!(parse_int("  -17kg"), -17.0);
        assert_eq!(parse_int("+5"), 5.0);
        assert_eq!(parse_int("3.9"), 3.0);
        assert!(parse_int("abc").is_nan());
        assert!(parse_int("").is_nan());
        assert_eq!(
            parse_int("9007199254740993"),
            9_007_199_254_740_992.0,
            "the nearest double"
        );
    }

    #[test]
    fn local_time_round_trips_through_the_operating_system() {
        let ms = local_ms(2026, 11, 10, 15, 3, 25);
        assert_eq!(local_parts(ms), (2026, 11, 10, 15, 3, 25));
        let start_of_day = local_ms(2026, 11, 10, 0, 0, 0);
        assert_eq!(local_parts(start_of_day), (2026, 11, 10, 0, 0, 0));
        assert_eq!(start_of_day % 1000, 0);
    }

    #[test]
    fn local_utc_offset_puts_a_utc_reading_on_the_local_wall_clock() {
        for ms in [0_i64, 951_782_400_000, 1_796_915_000_000] {
            let shifted = local_utc_offset_secs(ms) * 1000;
            assert_eq!(utc_parts(ms + shifted), local_parts(ms), "at {ms}");
        }
    }

    #[test]
    fn utc_parts_ignore_the_zone() {
        // 2026-12-10T15:03:20.000Z
        assert_eq!(utc_parts(1_796_915_000_000), (2026, 11, 10, 15, 3, 20));
        assert_eq!(iso_string(1_796_915_000_000), "2026-12-10T15:03:20.000Z");
        assert_eq!(
            parse_iso_ms("2026-12-10T15:03:20.000Z"),
            Some(1_796_915_000_000)
        );
        assert_eq!(
            parse_iso_ms("2026-12-10T15:03:00.000Z"),
            Some(1_796_914_980_000)
        );
    }
}
