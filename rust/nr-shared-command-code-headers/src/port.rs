//! Rust port of `open-sse/shared/commandCodeHeaders.js`.

#![forbid(unsafe_code)]

mod data;
mod pinned;

use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

fn js_truthy(value: &Value) -> bool {
    nr_jsw::truthy(value)
}

fn replacement(ch: char) -> Option<&'static str> {
    Some(match ch {
        '&' => " and ",
        '🦄' => " unicorn ",
        '♥' => " love ",
        'ß' => "ss",
        'ẞ' => "Ss",
        'ä' => "ae",
        'Ä' => "Ae",
        'ö' => "oe",
        'Ö' => "Oe",
        'ü' => "ue",
        'Ü' => "Ue",
        'Æ' => "AE",
        'æ' => "ae",
        'Ø' => "O",
        'ø' => "o",
        'Œ' => "OE",
        'œ' => "oe",
        'Ð' => "D",
        'ð' => "d",
        'Đ' => "D",
        'đ' => "d",
        'Þ' => "TH",
        'þ' => "th",
        'Ł' => "L",
        'ł' => "l",
        'ı' => "i",
        _ => return None,
    })
}

fn transliterate(value: &str) -> String {
    let mut replaced = String::new();
    for ch in value.chars() {
        if let Some(text) = replacement(ch) {
            replaced.push_str(text);
        } else {
            replaced.push(ch);
        }
    }
    replaced
        .nfd()
        .filter(|ch| !('\u{0300}'..='\u{036f}').contains(ch))
        .collect()
}

fn decamelize(value: &str) -> String {
    let patterns = [
        (r"([A-Z]{2,})(\d+)", "$1 $2"),
        (r"([a-z\d]+)([A-Z]{2,})", "$1 $2"),
        (r"([a-z\d])([A-Z])", "$1 $2"),
        (r"([A-Z]+)([A-Z][a-rt-z\d]+)", "$1 $2"),
    ];
    patterns
        .iter()
        .fold(value.to_owned(), |current, (pattern, replacement)| {
            Regex::new(pattern)
                .map(|regex| regex.replace_all(&current, *replacement).into_owned())
                .unwrap_or(current)
        })
}

fn stringify(value: &Value) -> String {
    nr_jsw::to_string(value)
}

/// Port of `slugifyPath` (`open-sse/shared/commandCodeHeaders.js:40`).
pub fn slugify_path(value: Value) -> Result<Value, String> {
    let input = if value.is_null() {
        String::new()
    } else {
        stringify(&value)
    };
    let decamelized = decamelize(&transliterate(&input));
    let lowered = nr_jsw::to_lower(&decamelized);
    let mut output = String::new();
    let mut dash = false;
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if dash && !output.is_empty() {
                output.push('-');
            }
            dash = false;
            output.push(ch);
        } else {
            dash = true;
        }
    }
    Ok(Value::String(output))
}

fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    for byte in &mut bytes {
        *byte = (pinned::random() * 256.0).floor() as u8;
    }
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let hex = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn sha_uuid(session_id: &Value) -> String {
    let digest = Sha256::digest(stringify(session_id).as_bytes());
    let hex = hex::encode(digest);
    let nibble = u8::from_str_radix(&hex[16..17], 16).unwrap_or(0);
    let variant = format!("{:x}", (nibble & 3) | 8);
    format!(
        "{}-{}-4{}-{}{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        variant,
        &hex[17..20],
        &hex[20..32]
    )
}

/// Port of `toCommandCodeSessionUuid` (`open-sse/shared/commandCodeHeaders.js:48`).
pub fn to_command_code_session_uuid(session_id: Value) -> Result<Value, String> {
    if !js_truthy(&session_id) {
        return Ok(Value::String(random_uuid()));
    }
    Ok(Value::String(sha_uuid(&session_id)))
}

fn project_slug() -> &'static Value {
    static VALUE: OnceLock<Value> = OnceLock::new();
    VALUE.get_or_init(|| slugify_path(Value::String(nr_jsw::env::cwd())).unwrap_or(Value::Null))
}

fn static_headers() -> &'static Value {
    static VALUE: OnceLock<Value> = OnceLock::new();
    VALUE.get_or_init(|| {
        // INFALLIBLE: data::TABLES is this crate's own literal of the registry entry; a malformed
        // text would fail every recorded case, not one input.
        serde_json::from_str(data::TABLES).expect("commandcode registry literal parses")
    })
}

/// Port of `buildCommandCodeHeaders` (`open-sse/shared/commandCodeHeaders.js:58`).
pub fn build_command_code_headers(arg0: Value) -> Result<Value, String> {
    let arg = if nr_jsw::is_undefined(&arg0) {
        Value::Object(Map::new())
    } else {
        arg0
    };
    if arg.is_null() {
        return Err("TypeError: Cannot destructure property 'apiKey' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    let get = |key: &str| {
        arg.as_object()
            .and_then(|object| object.get(key))
            .cloned()
            .unwrap_or_else(crate::js::undefined)
    };
    let session = get("sessionId");
    let mut headers = Map::new();
    headers.insert(
        "Content-Type".into(),
        Value::String("application/json".into()),
    );
    if let Some(table) = static_headers()
        .get("commandcode")
        .and_then(|v| v.get("headers"))
        .and_then(Value::as_object)
    {
        for (key, value) in table {
            headers.insert(key.clone(), value.clone());
        }
    }
    headers.insert("x-project-slug".into(), project_slug().clone());
    headers.insert(
        "x-session-id".into(),
        if js_truthy(&session) {
            session
        } else {
            Value::String(random_uuid())
        },
    );
    let api_key = get("apiKey");
    if js_truthy(&api_key) {
        headers.insert(
            "Authorization".into(),
            Value::String(format!("Bearer {}", stringify(&api_key))),
        );
    }
    let accept = get("accept");
    if js_truthy(&accept) {
        headers.insert("Accept".into(), accept);
    }
    Ok(Value::Object(headers))
}
