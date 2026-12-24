//! Port of `open-sse/utils/claudeCloaking.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MASK: u64 = u64::MAX;
const P1: u64 = 0x9E3779B185EBCA87;
const P2: u64 = 0xC2B2AE3D27D4EB4F;
const P3: u64 = 0x165667B19E3779F9;
const P4: u64 = 0x85EBCA77C2B2AE63;
const P5: u64 = 0x27D4EB2F165667C5;
const BILLING: &str = "x-anthropic-billing-header:";

fn err(kind: &str, message: &str) -> String {
    format!("{kind}: {message}")
}
fn undef() -> Value {
    json!({"$undefined": true})
}
fn is_undef(v: &Value) -> bool {
    v == &undef()
}
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(js_string).collect::<Vec<_>>().join(","),
        _ => "[object Object]".into(),
    }
}
fn js_string_for_concat(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().map(js_string).collect::<Vec<_>>().join(","),
        _ => js_string(v),
    }
}
fn js_type(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
        Value::Array(_) => "object",
        Value::Object(_) => "object",
    }
}
fn prop<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}
fn billing_text(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.starts_with(BILLING))
}
#[expect(dead_code, reason = "retained source helper")]
fn is_billing(v: &Value) -> bool {
    if !v.is_object() {
        return false;
    }
    if let Some(a) = prop(v, "system").and_then(Value::as_array)
        && a.iter().any(|x| prop(x, "text").is_some_and(billing_text))
    {
        return true;
    }
    prop(v, "system").is_some_and(billing_text)
        || prop(v, "x-anthropic-billing-header").is_some_and(billing_text)
}
fn bytes(v: &Value) -> Result<Vec<u8>, String> {
    if v.is_string() {
        return Err(err(
            "SyntaxError",
            &format!("Cannot convert {} to a BigInt", js_string(v)),
        ));
    }
    if let Some(a) = v.as_array() {
        let mut out = Vec::new();
        for item in a {
            let Some(n) = item.as_u64() else {
                return Err(err(
                    "SyntaxError",
                    &format!("Cannot convert {} to a BigInt", js_string(item)),
                ));
            };
            out.push(n as u8);
        }
        return Ok(out);
    }
    let b = prop(v, "$buffer")
        .and_then(Value::as_str)
        .ok_or_else(|| err("TypeError", "buffer is not a Buffer"))?;
    decode_b64(b).ok_or_else(|| err("TypeError", "Invalid base64"))
}
fn decode_b64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let n = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | n as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
fn rot(x: u64, n: u32) -> u64 {
    x.rotate_left(n)
}
fn round(a: u64, i: u64) -> u64 {
    rot(a.wrapping_add(i.wrapping_mul(P2)), 31).wrapping_mul(P1)
}
fn xx(data: &[u8], seed: u64) -> u64 {
    let mut o = 0;
    let mut h;
    if data.len() >= 32 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while o + 32 <= data.len() {
            v1 = round(
                v1,
                u64::from_le_bytes(data[o..o + 8].try_into().unwrap_or([0; 8])),
            );
            o += 8;
            v2 = round(
                v2,
                u64::from_le_bytes(data[o..o + 8].try_into().unwrap_or([0; 8])),
            );
            o += 8;
            v3 = round(
                v3,
                u64::from_le_bytes(data[o..o + 8].try_into().unwrap_or([0; 8])),
            );
            o += 8;
            v4 = round(
                v4,
                u64::from_le_bytes(data[o..o + 8].try_into().unwrap_or([0; 8])),
            );
            o += 8;
        }
        h = rot(v1, 1)
            .wrapping_add(rot(v2, 7))
            .wrapping_add(rot(v3, 12))
            .wrapping_add(rot(v4, 18));
        for v in [v1, v2, v3, v4] {
            h = (h ^ round(0, v)).wrapping_mul(P1).wrapping_add(P4);
        }
    } else {
        h = seed.wrapping_add(P5);
    }
    h = h.wrapping_add(data.len() as u64);
    while o + 8 <= data.len() {
        let n = u64::from_le_bytes(data[o..o + 8].try_into().unwrap_or([0; 8]));
        h ^= round(0, n);
        h = rot(h, 27).wrapping_mul(P1).wrapping_add(P4);
        o += 8;
    }
    if o + 4 <= data.len() {
        let n = u32::from_le_bytes(data[o..o + 4].try_into().unwrap_or([0; 4])) as u64;
        h ^= n.wrapping_mul(P1);
        h = rot(h, 23).wrapping_mul(P2).wrapping_add(P3);
        o += 4;
    }
    while o < data.len() {
        h ^= (data[o] as u64).wrapping_mul(P5);
        h = rot(h, 11).wrapping_mul(P1);
        o += 1;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^= h >> 32;
    h & MASK
}

fn js_json_stringify(v: &Value) -> String {
    nr_jsw::stringify(v)
}

fn is_string(v: &Value) -> bool {
    matches!(v, Value::String(_))
}

fn clone_object(v: &Value) -> Value {
    if let Some(o) = v.as_object() {
        return Value::Object(o.clone());
    }
    if let Some(a) = v.as_array() {
        let mut o = serde_json::Map::new();
        for (i, item) in a.iter().enumerate() {
            o.insert(i.to_string(), item.clone());
        }
        return Value::Object(o);
    }
    v.clone()
}

fn set_prop(v: &mut Value, key: &str, value: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_string(), value);
    }
}

fn delete_prop(v: &mut Value, key: &str) {
    if let Some(o) = v.as_object_mut() {
        o.shift_remove(key);
    }
}

fn billing_header(payload: &Value, options: &Value) -> Result<String, String> {
    if options.is_null() {
        return Err(err(
            "TypeError",
            "Cannot read properties of null (reading 'entrypoint')",
        ));
    }
    let empty_options = json!({});
    let options = if is_undef(options) {
        &empty_options
    } else {
        options
    };
    let version = prop(options, "version")
        .filter(|v| nr_jsw::truthy(v))
        .map(js_string)
        .unwrap_or_else(|| "2.1.337".into());
    let entrypoint = prop(options, "entrypoint")
        .filter(|v| nr_jsw::truthy(v))
        .map(js_string)
        .unwrap_or_else(|| "cli".into());
    let hash = compute_build_hash(
        extract_first_user_message_text(payload.clone()).unwrap_or_else(|_| json!("")),
        json!(version.clone()),
    )?;
    let hash = hash.as_str().unwrap_or("000");
    Ok(format!(
        "{BILLING} cc_version={version}.{hash}; cc_entrypoint={entrypoint}; cch=00000;"
    ))
}

/// file.js:61
pub fn xx_hash64(buffer: Value, seed: Value) -> Result<Value, String> {
    let seed = match seed {
        v if is_undef(&v) => 0,
        Value::Object(o) if o.get("$bigint").is_some() => o
            .get("$bigint")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err(
                    "TypeError",
                    "Cannot mix BigInt and other types, use explicit conversions",
                )
            })?
            .parse::<u64>()
            .map_err(|_| err("SyntaxError", "Cannot convert invalid BigInt to a number"))?,
        _ => {
            return Err(err(
                "TypeError",
                "Cannot mix BigInt and other types, use explicit conversions",
            ));
        }
    };
    let data = bytes(&buffer)?;
    Ok(json!({"$bigint":xx(&data,seed).to_string()}))
}

/// file.js:137
pub fn find_billing_text(body: Value) -> Result<Value, String> {
    if let Some(a) = prop(&body, "system").and_then(Value::as_array) {
        for x in a {
            if let Some(t) = prop(x, "text")
                && billing_text(t)
            {
                return Ok(t.clone());
            }
        }
    }
    if let Some(v) = prop(&body, "system").filter(|v| billing_text(v)) {
        return Ok((*v).clone());
    }
    if let Some(v) = prop(&body, "x-anthropic-billing-header").filter(|v| billing_text(v)) {
        return Ok((*v).clone());
    }
    Ok(Value::Null)
}

/// file.js:167
pub fn extract_first_user_message_text(body: Value) -> Result<Value, String> {
    for m in prop(&body, "messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if prop(m, "role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        if let Some(s) = prop(m, "content").and_then(Value::as_str) {
            return Ok(json!(s));
        }
        let mut fallback = None;
        for b in prop(m, "content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if prop(b, "type").and_then(Value::as_str) == Some("text")
                && let Some(t) = prop(b, "text").and_then(Value::as_str)
            {
                if fallback.is_none() {
                    fallback = Some(t);
                }
                if !t
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with("<system-reminder>")
                {
                    return Ok(json!(t));
                }
            }
        }
        if let Some(t) = fallback {
            return Ok(json!(t));
        }
    }
    Ok(json!(""))
}

/// file.js:186
pub fn compute_build_hash(message_text: Value, version: Value) -> Result<Value, String> {
    if message_text.is_null() || is_undef(&message_text) {
        return Err(err(
            "TypeError",
            "Cannot read properties of null (reading 'length')",
        ));
    }
    let mut input = "59cf53e54c78".to_string();
    if let Value::String(s) = &message_text {
        let u: Vec<u16> = s.encode_utf16().collect();
        for i in [4, 7, 20] {
            let code = u.get(i).copied().unwrap_or(0x30);
            input.push(char::from_u32(code as u32).unwrap_or('0'));
        }
    } else {
        input.push_str("000");
    }
    input.push_str(&js_string_for_concat(&version));
    let d = Sha256::digest(input.as_bytes());
    Ok(json!(hex::encode(&d[..2])[..3].to_string()))
}

/// file.js:196
pub fn compute_cch(body_string: Value) -> Result<Value, String> {
    let Some(mut s) = body_string.as_str().map(str::to_owned) else {
        return Err(err("TypeError", "bodyString.replace is not a function"));
    };
    let re = regex::Regex::new(r#"\"model\":\"[^\"]*\""#).map_err(|e| e.to_string())?;
    s = re.replace_all(&s, "\"model\":\"\"").to_string();
    let re2 = regex::Regex::new(r#"\"max_tokens\":\d+,|,?\"max_tokens\":\d+"#)
        .map_err(|e| e.to_string())?;
    s = re2.replace_all(&s, "").to_string();
    Ok(json!(format!(
        "{:05x}",
        xx(s.as_bytes(), 0x4D659218E32A3268) & 0xFFFFF
    )))
}

/// file.js:206
pub fn is_official_anthropic_base(base_url: Value) -> Result<Value, String> {
    let raw = if base_url.is_null() || !nr_jsw::truthy(&base_url) {
        String::new()
    } else {
        js_string(&base_url).trim().to_string()
    };
    if raw.is_empty() {
        return Ok(json!(true));
    }
    let Some(rest) = raw.strip_prefix("https://") else {
        return Ok(json!(false));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    Ok(json!(
        authority == "api.anthropic.com" || authority == "api.anthropic.com:443"
    ))
}

/// file.js:854
pub fn extract_claude_session_id_from_user_id(user_id: Value) -> Result<Value, String> {
    let Some(s) = user_id.as_str() else {
        return Ok(Value::Null);
    };
    if s.is_empty() {
        return Ok(Value::Null);
    }
    if s.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(s)
            && let Some(x) = prop(&v, "session_id").and_then(Value::as_str)
        {
            let x = x.strip_prefix("claude:").unwrap_or(x);
            let x = nr_jsw::js_trim(x);
            if !x.is_empty() {
                return Ok(json!(x));
            }
        }
        return Ok(Value::Null);
    }
    let x = s.strip_prefix("claude:").unwrap_or(s);
    let x = nr_jsw::js_trim(x);
    let x = x.strip_prefix('\u{feff}').unwrap_or(&x);
    Ok(if x.is_empty() { Value::Null } else { json!(x) })
}

mod pinned;

const BETA_CODE: &str = "claude-code-20250219";
const BETA_REDACT_THINKING: &str = "redact-thinking-2026-02-12";

/// `shouldDropRedactThinking` (claudeCloaking.js:267-270)
fn should_drop_redact_thinking(body: &Value) -> bool {
    matches!(
        prop(body, "thinking")
            .and_then(|v| prop(v, "display"))
            .and_then(Value::as_str),
        Some("summarized") | Some("updates")
    )
}

const BETA_OAUTH: &str = "oauth-2025-04-20";
const BETA_1M: &str = "context-1m-2025-08-07";
const BETA_INTERLEAVED: &str = "interleaved-thinking-2025-05-14";
const BETA_TOKEN_COUNT: &str = "thinking-token-count-2026-05-13";
const BETA_CONTEXT: &str = "context-management-2025-06-27";
const BETA_MID_SYSTEM: &str = "mid-conversation-system-2026-04-07";
const BETA_MID_OUTPUT: &str = "mid-conversation-output-config-2026-07-01";
const BETA_PER_TURN: &str = "per-turn-control-2026-07-01";
const BETA_TOOL_CHANGES: &str = "mid-conversation-tool-changes-2026-07-01";
const BETA_INLINE: &str = "inline-tools-2026-09-15";
const BETA_ADVISOR: &str = "advisor-tool-2026-03-01";
const BETA_ADVANCED: &str = "advanced-tool-use-2025-11-20";
const BETA_EFFORT: &str = "effort-2025-11-24";
const BETA_CLEAR: &str = "mid-conversation-system-clear-at-2026-08-21";
const BETA_DANGEROUS: &str = "dangerous-tool-use-2026-09-03";
const BETA_FALLBACK: &str = "server-side-fallback-2026-06-01";
const BETA_CREDIT: &str = "fallback-credit-2026-06-01";
const BETA_STRUCTURED: &str = "structured-outputs-2025-12-15";
const BETA_BINDING: &str = "thinking-binding-controls-2026-08-01";
const BETA_DISPLAY: &str = "thinking-display-updates-2026-08-18";
const BETA_RESUME: &str = "thinking-resumption-2026-07-17";
const BETA_CACHE: &str = "extended-cache-ttl-2025-04-11";
const BETA_EVICT: &str = "prompt-caching-evict-2026-05-12";
const BETA_DIAG: &str = "cache-diagnosis-2026-04-07";
const BETA_FAST: &str = "fast-mode-2026-02-01";
const BETA_AFK: &str = "afk-mode-2026-01-31";

fn header(v: &Value, name: &str) -> String {
    v.as_object()
        .and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
        .map(|(_, v)| js_string(v))
        .unwrap_or_default()
}
fn str_prop(v: &Value, key: &str) -> String {
    prop(v, key).map(js_string).unwrap_or_default()
}
fn flags(v: &str) -> Vec<String> {
    v.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}
fn add_flag(out: &mut Vec<String>, flag: &str) {
    if !out.iter().any(|x| x == flag) {
        out.push(flag.into());
    }
}
fn has_flag(out: &[String], flag: &str) -> bool {
    out.iter().any(|x| x == flag)
}
fn bool_prop(v: &Value, key: &str) -> bool {
    prop(v, key).is_some_and(nr_jsw::truthy)
}
fn is_obj(v: &Value) -> bool {
    v.is_object() && !is_undef(v)
}
fn lower(v: &Value, key: &str) -> String {
    str_prop(v, key).to_ascii_lowercase()
}
fn canonical_model(v: &Value) -> String {
    let s = js_string(v).to_ascii_lowercase();
    s.trim_end_matches(']')
        .rsplit_once('[')
        .map_or(s.clone(), |(head, _)| head.to_owned())
        .rsplit_once('/')
        .map_or_else(|| s.clone(), |(_, tail)| tail.to_owned())
}
fn heavy_model(v: &Value) -> bool {
    let s = canonical_model(v);
    s.starts_with("claude-opus") || s.starts_with("claude-sonnet")
}
fn requested_has(requested: &[String], flag: &str) -> bool {
    requested.iter().any(|x| x == flag)
}
fn body_has_mid_system(body: &Value) -> bool {
    let mut user = false;
    for m in prop(body, "messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if str_prop(m, "role") == "user" {
            user = true;
        }
        if user && str_prop(m, "role") == "system" {
            return true;
        }
    }
    false
}
fn body_has_tool(body: &Value, needle: &str) -> bool {
    prop(body, "tools")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter().any(|t| {
                str_prop(t, "type").to_ascii_lowercase().contains(needle)
                    || str_prop(t, "name").to_ascii_lowercase().contains(needle)
            })
        })
}
fn body_has_clear(body: &Value) -> bool {
    prop(body, "messages")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter().any(|m| {
                prop(m, "clear_at").is_some()
                    || prop(m, "content")
                        .and_then(Value::as_array)
                        .is_some_and(|c| c.iter().any(|b| prop(b, "clear_at").is_some()))
            })
        })
}
fn body_has_cache(body: &Value) -> bool {
    let has =
        |v: &Value| prop(v, "cache_control").and_then(|x| prop(x, "ttl")) == Some(&json!("1h"));
    prop(body, "messages")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter().any(|m| {
                prop(m, "content")
                    .and_then(Value::as_array)
                    .is_some_and(|c| c.iter().any(has))
            })
        })
}
fn uuid_from_random() -> String {
    let mut b = [0_u8; 16];
    for byte in &mut b {
        *byte = (pinned::random() * 256.0).floor() as u8;
    }
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    [8, 13, 18, 23].iter().all(|&i| bytes.get(i) == Some(&b'-'))
        && bytes.len() == 36
        && bytes
            .iter()
            .enumerate()
            .all(|(i, c)| [8, 13, 18, 23].contains(&i) || c.is_ascii_hexdigit())
}
fn ensure_identity_prompt(mut body: Value) -> Value {
    if prop(&body, "system")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|x| str_prop(x, "text").contains("You are Claude Code"))
        })
    {
        return body;
    }
    let block =
        json!({"type":"text","text":"You are Claude Code, Anthropic's official CLI for Claude."});
    let system = prop(&body, "system").cloned();
    set_prop(
        &mut body,
        "system",
        match system {
            Some(Value::Array(mut a)) => {
                a.insert(0, block);
                Value::Array(a)
            }
            Some(Value::String(s)) => json!([block,{"type":"text","text":s}]),
            _ => json!([block]),
        },
    );
    body
}

/// file.js:346
pub fn detect_claude_code_request(headers: Value, body: Value) -> Result<Value, String> {
    let ua = header(&headers, "user-agent");
    let entrypoint = regex::Regex::new(r"(?i)claude-cli/\d+\.\d+\.\d+\s+\(external,\s*([^,)]+)")
        .ok()
        .and_then(|r| r.captures(&ua))
        .and_then(|c| c.get(1))
        .map_or(String::new(), |m| m.as_str().trim().into());
    let beta = flags(&header(&headers, "anthropic-beta"));
    let billing = !find_billing_text(body.clone())?.is_null();
    let uid = prop(&body, "metadata")
        .and_then(|m| prop(m, "user_id"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let native = ["cli", "sdk-cli", "sdk-ts", "claude-vscode"].contains(&entrypoint.as_str());
    let strong = header(&headers, "x-app").trim().eq_ignore_ascii_case("cli")
        && !entrypoint.is_empty()
        && (has_flag(&beta, BETA_CODE) || billing);
    Ok(json!({
        "confirmed": strong && native && (uid || billing),
        "strong": strong,
        "native": native,
        "entrypoint": entrypoint,
        "hasClaudeCodeBeta": has_flag(&beta, BETA_CODE),
        "billing": billing,
        "userId": uid,
    }))
}

/// file.js:373
pub fn apply_claude_fingerprint_headers(
    headers: &mut Value,
    credentials: Value,
    body: Value,
) -> Result<Value, String> {
    if headers.is_null() || !nr_jsw::truthy(headers) || headers.is_array() {
        return Ok(undef());
    }
    let Some(out) = headers.as_object_mut() else {
        return Err(err(
            "TypeError",
            &format!(
                "Cannot create property 'X-Stainless-Arch' on {} '{}'",
                js_type(headers),
                js_string(headers)
            ),
        ));
    };
    out.insert("X-Stainless-Arch".into(), json!("arm64"));
    out.insert("X-Stainless-Os".into(), json!("MacOS"));
    let raw = prop(&credentials, "rawHeaders")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if detect_claude_code_request(raw.clone(), body)?
        .get("confirmed")
        .is_some_and(|v| v == &Value::Bool(true))
    {
        for name in [
            "x-client-request-id",
            "x-claude-code-agent-id",
            "x-claude-code-parent-agent-id",
        ] {
            let value = header(&raw, name);
            if !value.is_empty() {
                out.insert(name.into(), json!(value));
            }
        }
    }
    Ok(undef())
}

/// file.js:405
pub fn sanitize_claude_request_params(body: Value, provider: Value) -> Result<Value, String> {
    if !is_obj(&body) {
        return Ok(body);
    }
    let mut result = body.clone();
    let caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
        provider,
        prop(&body, "model").cloned().unwrap_or_else(undef),
        None,
    )
    .unwrap_or_else(|_| json!({}));
    let thinking = prop(&body, "thinking")
        .and_then(|v| prop(v, "type"))
        .is_some_and(|v| v == "enabled" || v == "adaptive");
    let forced = prop(&body, "tool_choice")
        .is_some_and(|v| v == "any" || lower(v, "type") == "any" || lower(v, "type") == "tool");
    if forced && (thinking || caps.get("forcedToolChoice") == Some(&Value::Bool(false))) {
        let disable = prop(&body, "tool_choice")
            .and_then(|v| prop(v, "disable_parallel_tool_use"))
            .cloned();
        if caps.get("forcedToolChoice") == Some(&Value::Bool(false))
            || caps.get("thinkingCanDisable") == Some(&Value::Bool(false))
        {
            let mut tc = serde_json::Map::new();
            tc.insert("type".into(), json!("auto"));
            if let Some(v) = disable {
                tc.insert("disable_parallel_tool_use".into(), v);
            }
            if let Some(o) = result.as_object_mut() {
                o.insert("tool_choice".into(), Value::Object(tc));
            }
        } else if let Some(o) = result.as_object_mut() {
            o.shift_remove("thinking");
            if let Some(Value::Object(c)) = o.get_mut("output_config") {
                c.shift_remove("effort");
                if c.is_empty() {
                    o.shift_remove("output_config");
                }
            }
        }
    }
    if let Some(o) = result.as_object_mut() {
        o.shift_remove("top_k");
        let result_thinking = o
            .get("thinking")
            .and_then(|v| prop(v, "type"))
            .is_some_and(|v| v == "enabled" || v == "adaptive");
        if o.contains_key("top_p")
            && (o.get("temperature").is_some()
                || result_thinking
                    && o.get("top_p")
                        .and_then(Value::as_f64)
                        .is_none_or(|x| x < 0.95))
        {
            o.shift_remove("top_p");
        }
    }
    Ok(result)
}

/// file.js:570
pub fn is_unified_rate_limit_rejection(headers: Value) -> Result<Value, String> {
    let s = |n| lower(&headers, n);
    let a = s("anthropic-ratelimit-unified-status");
    let h = s("anthropic-ratelimit-unified-5h-status");
    let d = s("anthropic-ratelimit-unified-7d-status");
    if h == "rejected" || d == "rejected" {
        return Ok(json!(true));
    }
    if a != "rejected" {
        return Ok(json!(false));
    }
    let over = s("anthropic-ratelimit-unified-7d_oi-status") == "rejected"
        || s("anthropic-ratelimit-unified-overage-status") == "rejected"
        || !str_prop(
            &headers,
            "anthropic-ratelimit-unified-overage-disabled-reason",
        )
        .trim()
        .is_empty()
        || s("anthropic-ratelimit-unified-representative-claim").contains("overage");
    let allowed = |x: &str| x == "allowed" || x == "allowed_warning";
    Ok(json!(!(over && allowed(&h) && allowed(&d))))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_date_ms(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let (date, time) = s.split_once('T').unwrap_or((s, ""));
    let mut d = date.split('-');
    let year = d.next()?.parse::<i64>().ok()?;
    let month = d.next()?.parse::<i64>().ok()?;
    let day = d.next()?.parse::<i64>().ok()?;
    let (hour, minute, second, millis) = if time.is_empty() {
        (0, 0, 0, 0)
    } else {
        let time = time
            .strip_suffix('Z')
            .or_else(|| time.strip_suffix(" GMT"))?;
        let mut t = time.split(':');
        let hour = t.next()?.parse::<i64>().ok()?;
        let minute = t.next()?.parse::<i64>().ok()?;
        let sec = t.next()?;
        let (second, millis) = sec.split_once('.').unwrap_or((sec, "0"));
        let millis = format!("{millis:0<3}")[..3].parse::<i64>().ok()?;
        (hour, minute, second.parse().ok()?, millis)
    };
    Some(
        (days_from_civil(year, month, day) * 86_400_000
            + hour * 3_600_000
            + minute * 60_000
            + second * 1000
            + millis) as f64,
    )
}

fn parse_reset_value(raw: &str, now: &mut dyn FnMut() -> f64) -> Option<f64> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value.chars().all(|c| c.is_ascii_digit())
        || value.split_once('.').is_some_and(|(a, b)| {
            !a.is_empty()
                && !b.is_empty()
                && a.chars().all(|c| c.is_ascii_digit())
                && b.chars().all(|c| c.is_ascii_digit())
        })
    {
        let numeric = value.parse::<f64>().ok()?;
        return Some(if numeric < 1_000_000_000.0 {
            now() + numeric * 1000.0
        } else {
            numeric * 1000.0
        });
    }
    if let Some(ms) = parse_date_ms(value) {
        return Some(ms);
    }
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() == 6 && parts[5].eq_ignore_ascii_case("GMT") {
        let months = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let month = months
            .iter()
            .position(|m| m.eq_ignore_ascii_case(parts[2]))? as i64
            + 1;
        let day = parts[1].parse::<i64>().ok()?;
        let year = parts[3].parse::<i64>().ok()?;
        let mut t = parts[4].split(':');
        let h = t.next()?.parse::<i64>().ok()?;
        let m = t.next()?.parse::<i64>().ok()?;
        let sec = t.next()?.parse::<i64>().ok()?;
        return Some(
            (days_from_civil(year, month, day) * 86_400_000
                + h * 3_600_000
                + m * 60_000
                + sec * 1000) as f64,
        );
    }
    None
}

/// file.js:604
pub fn parse_claude_reset_ms(headers: Value) -> Result<Value, String> {
    parse_claude_reset_ms_at(headers, &mut || pinned::now_ms())
}

pub fn parse_claude_reset_ms_at(
    headers: Value,
    now: &mut dyn FnMut() -> f64,
) -> Result<Value, String> {
    if !is_unified_rate_limit_rejection(headers.clone())?
        .as_bool()
        .unwrap_or(false)
    {
        return Ok(Value::Null);
    }
    let initial_now = now();
    let mut vals = Vec::new();
    let mut add = |raw: String| {
        if let Some(value) = parse_reset_value(&raw, now).filter(|value| *value > initial_now) {
            vals.push(value);
        }
    };
    add(header(&headers, "retry-after"));
    if lower(&headers, "anthropic-ratelimit-unified-5h-status") == "rejected" {
        add(header(&headers, "anthropic-ratelimit-unified-5h-reset"));
    }
    if lower(&headers, "anthropic-ratelimit-unified-7d-status") == "rejected" {
        add(header(&headers, "anthropic-ratelimit-unified-7d-reset"));
    }
    if lower(&headers, "anthropic-ratelimit-unified-7d_oi-status") == "rejected" {
        add(header(&headers, "anthropic-ratelimit-unified-7d_oi-reset"));
    }
    add(header(&headers, "anthropic-ratelimit-unified-reset"));
    if vals.is_empty() {
        return Ok(Value::Null);
    }
    Ok(json!(
        vals.into_iter()
            .fold(f64::NEG_INFINITY, f64::max)
            .min(initial_now + 604_800_000.0 + 3_600_000.0)
    ))
}

/// file.js:432
pub fn finalize_claude_request(
    body: Value,
    provider: Value,
    config_format: Value,
    credentials: Value,
) -> Result<Value, String> {
    finalize_claude_request_at(body, provider, config_format, credentials, &mut || {
        pinned::now_ms()
    })
}

/// The same with the clock injected: the account identity cache is read against `now`.
pub fn finalize_claude_request_at(
    body: Value,
    provider: Value,
    config_format: Value,
    credentials: Value,
    now: &mut dyn FnMut() -> f64,
) -> Result<Value, String> {
    if !is_obj(&body) || config_format != "claude" {
        return Ok(body);
    }
    let compatible =
        provider == "claude" || js_string(&provider).starts_with("anthropic-compatible-");
    if !compatible {
        return Ok(body);
    }
    let base = prop(&credentials, "runtimeTransport")
        .and_then(|v| prop(v, "baseUrl"))
        .or_else(|| prop(&credentials, "providerSpecificData").and_then(|v| prop(v, "baseUrl")))
        .cloned()
        .unwrap_or_else(|| json!(""));
    if provider != "claude" && !is_official_anthropic_base(base)?.as_bool().unwrap_or(false) {
        return strip_billing_header(body);
    }
    let token = prop(&credentials, "accessToken").or_else(|| prop(&credentials, "apiKey"));
    if !token.is_some_and(|v| js_string(v).contains("sk-ant-oat")) {
        return Ok(body);
    }
    let body = sanitize_claude_request_params(body, provider)?;
    // `finalizeClaudeRequest` (claudeCloaking.js:432-447) does not cloak: `applyCloaking` is the
    // translator's step (`formats/claude.js:816`, ported in `formats_claude.rs`). The port called
    // it here a second time; the e2e comparison showed the same verdicts without it, so this is a
    // parity correction, not a fix for a measured difference.
    // `rebuildClaudeUserId(ensureClaudeIdentityPrompt(stripBillingHeader(body)), credentials)`
    // (claudeCloaking.js:445): the translator's `applyCloaking` already inserted a billing block;
    // it is STRIPPED here so the one re-inserted below is built from the final body and signed.
    // Skipping the strip left the stale block in place and the identity prompt after it.
    let mut body = ensure_identity_prompt(strip_billing_header(body)?);
    let seed = prop(&credentials, "connectionId")
        .or_else(|| prop(&credentials, "refreshToken"))
        .or_else(|| prop(&credentials, "accessToken"))
        .map(js_string)
        .unwrap_or_default();
    let user_id = prop(&body, "metadata")
        .and_then(|v| prop(v, "user_id"))
        .and_then(|v| v.as_str().map(str::to_owned));
    // The client's own session id, when it is a UUID, wins; otherwise the session manager
    // resolves one from the connection, the raw headers and the body (scope "claude").
    let client_session = user_id.as_deref().and_then(|s| {
        extract_claude_session_id_from_user_id(json!(s))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    });
    let resolved = match &client_session {
        Some(c) if is_uuid(c) => client_session.clone(),
        _ => {
            let options = json!({
                "headers": nr_jsw::get_undefined(&credentials, "rawHeaders"),
                "body": body.clone(),
                "connectionId": nr_jsw::get_undefined(&credentials, "connectionId"),
                "scope": "claude",
            });
            nr_xlate_shared::utils_session_manager::resolve_session_id(options)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
        }
    };
    // Gateway-derived session keys are not UUIDs: map them to a stable UUID.
    let session = match &resolved {
        Some(r) if is_uuid(r) => r.clone(),
        _ => {
            let key = match resolved.as_deref() {
                Some("") | None => uuid_from_random(),
                Some(r) => r.to_owned(),
            };
            derive_uuid(&format!("claude-session:{key}"))
        }
    };
    let device = hex::encode(Sha256::digest(format!("claude-device:{seed}").as_bytes()));
    // `connectionIdentity` (claudeCloaking.js:802-807): the uuid the account lookup stored for
    // this connection, else one derived from the connection seed. The lookup runs before the
    // request is built (`ensureClaudeAccountIdentity`).
    let account_id = prop(&credentials, "connectionId")
        .map(js_string)
        .unwrap_or_default();
    let account = known_account_uuid(&account_id, now())
        .unwrap_or_else(|| derive_uuid(&format!("claude-account:{seed}")));
    let mut uid =
        format!(r#"{{"device_id":"{device}","account_uuid":"{account}","session_id":"{session}""#);
    if let Some(parent) = user_id
        .as_deref()
        .and_then(parse_user_id_object)
        .and_then(|v| {
            v.get("parent_session_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        && is_uuid(&parent)
    {
        uid.push_str(&format!(r#","parent_session_id":"{parent}""#));
    }
    uid.push('}');
    let uid = json!(uid);
    let mut metadata = prop(&body, "metadata")
        .cloned()
        .unwrap_or_else(|| json!({}));
    set_prop(&mut metadata, "user_id", uid);
    set_prop(&mut body, "metadata", metadata);
    sign_claude_body(ensure_billing_header(body, json!({}))?)
}
/// file.js:449
pub fn apply_claude_request_headers(
    headers: &mut Value,
    provider: Value,
    model: Value,
    body: Value,
    credentials: Value,
) -> Result<Value, String> {
    let is_model = model.as_str().is_some_and(|s| s.starts_with("claude-"));
    let compatible = provider == "claude"
        || (js_string(&provider).starts_with("anthropic-compatible-") && is_model);
    if !is_obj(headers) || !nr_jsw::truthy(&model) || !compatible {
        return Ok(undef());
    }
    let base = prop(&credentials, "runtimeTransport")
        .and_then(|v| prop(v, "baseUrl"))
        .or_else(|| prop(&credentials, "providerSpecificData").and_then(|v| prop(v, "baseUrl")))
        .cloned()
        .unwrap_or_else(|| json!(""));
    let official =
        provider == "claude" || is_official_anthropic_base(base)?.as_bool().unwrap_or(false);
    if official && let Some(o) = headers.as_object_mut() {
        o.insert("Accept".into(), json!("application/json"));
        o.insert("Accept-Encoding".into(), json!("gzip, deflate, br, zstd"));
    }
    // Source claudeCloaking.js:464-470 always sets Anthropic-Beta; only the
    // Accept headers are restricted to official Anthropic endpoints.
    if let Some(o) = headers.as_object_mut() {
        let token = prop(&credentials, "accessToken").or_else(|| prop(&credentials, "apiKey"));
        let oauth = token.is_some_and(|v| js_string(v).contains("sk-ant-oat"));
        let client = prop(&credentials, "rawHeaders")
            .and_then(|v| prop(v, "anthropic-beta"))
            .filter(|v| !is_undef(v))
            .cloned()
            .unwrap_or_else(|| json!(""));
        let beta = select_claude_beta(
            model.clone(),
            body.clone(),
            json!({
                "oauth": oauth,
                "clientBeta": client,
                "firstParty": provider == "claude",
                "rawHeaders": prop(&credentials, "rawHeaders").cloned().unwrap_or_else(|| json!({})),
            }),
        )?;
        o.insert("Anthropic-Beta".into(), beta);
    }
    if provider == "claude" {
        apply_claude_fingerprint_headers(headers, credentials, body)?;
    }
    Ok(undef())
}
/// file.js:473
pub fn select_claude_beta(model: Value, body: Value, options: Value) -> Result<Value, String> {
    if options.is_null() {
        return Err(err(
            "TypeError",
            "Cannot read properties of null (reading 'oauth')",
        ));
    }
    let oauth = bool_prop(&options, "oauth");
    // Source claudeCloaking.js:474 destructures undefined clientBeta as its default "".
    let requested_value = prop(&options, "clientBeta")
        .filter(|v| !is_undef(v))
        .map_or_else(String::new, js_string);
    let requested = flags(&requested_value);
    let first_party = bool_prop(&options, "firstParty");
    // `detectClaudeCodeRequest(rawHeaders || {}, body).confirmed` (claudeCloaking.js:475-476):
    // a request from the confirmed native client starts from ITS OWN requested flags, minus
    // redact-thinking when the thinking display would contradict it; any other client starts empty.
    let raw_headers = prop(&options, "rawHeaders")
        .filter(|v| !is_undef(v))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let confirmed_native = prop(
        &detect_claude_code_request(raw_headers, body.clone())?,
        "confirmed",
    ) == Some(&json!(true));
    let drop_redact = should_drop_redact_thinking(&body);
    let mut out: Vec<String> = if confirmed_native && !requested.is_empty() {
        requested
            .iter()
            .filter(|flag| *flag != BETA_REDACT_THINKING || !drop_redact)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    // `oauth` goes right after claude-code when the client asked for it, else first
    // (claudeCloaking.js:480-483): the client's own flags keep their place after it.
    if confirmed_native && oauth && !out.iter().any(|f| f == BETA_OAUTH) {
        let at = out
            .iter()
            .position(|f| f == BETA_CODE)
            .map(|i| i + 1)
            .unwrap_or(0);
        out.insert(at, BETA_OAUTH.to_owned());
    }
    let heavy = heavy_model(&model);
    let mid = body_has_mid_system(&body) || requested_has(&requested, BETA_MID_SYSTEM);
    let disabled =
        prop(&body, "thinking").and_then(|v| prop(v, "type")) == Some(&json!("disabled"));
    add_flag(&mut out, BETA_CODE);
    if oauth {
        add_flag(&mut out, BETA_OAUTH);
    }
    if requested_has(&requested, BETA_1M) || js_string(&model).contains("[1m]") {
        add_flag(&mut out, BETA_1M);
    }
    for x in [BETA_INTERLEAVED, BETA_TOKEN_COUNT, BETA_CONTEXT] {
        add_flag(&mut out, x);
    }
    if mid {
        add_flag(&mut out, BETA_MID_SYSTEM);
    }
    if !canonical_model(&model).starts_with("claude-sonnet-5") && (first_party && heavy || mid) {
        add_flag(&mut out, BETA_TOOL_CHANGES);
    }
    if requested_has(&requested, BETA_MID_OUTPUT)
        || prop(&body, "messages")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|m| prop(m, "output_config").is_some()))
    {
        add_flag(&mut out, BETA_MID_OUTPUT);
    }
    if canonical_model(&model) == "claude-opus-5-5"
        || canonical_model(&model).contains("fable-5-1")
        || requested_has(&requested, BETA_PER_TURN)
    {
        add_flag(&mut out, BETA_PER_TURN);
    }
    if requested_has(&requested, "timing-2026-09-09") {
        add_flag(&mut out, "timing-2026-09-09");
    }
    if requested_has(&requested, BETA_INLINE) || first_party && heavy {
        add_flag(&mut out, BETA_INLINE);
    }
    if requested_has(&requested, BETA_ADVISOR)
        || first_party && heavy
        || body_has_tool(&body, "advisor_")
    {
        add_flag(&mut out, BETA_ADVISOR);
    }
    if requested_has(&requested, BETA_ADVANCED) || body_has_tool(&body, "tool_search") || heavy {
        add_flag(&mut out, BETA_ADVANCED);
    }
    if requested_has(&requested, BETA_CLEAR) || body_has_clear(&body) {
        add_flag(&mut out, BETA_CLEAR);
    }
    if requested_has(&requested, BETA_DANGEROUS) || prop(&body, "safeguards").is_some() {
        add_flag(&mut out, BETA_DANGEROUS);
    }
    if heavy {
        add_flag(&mut out, BETA_EFFORT);
    }
    if requested_has(&requested, BETA_FALLBACK) || prop(&body, "fallbacks").is_some() {
        add_flag(&mut out, BETA_FALLBACK);
    }
    if requested_has(&requested, BETA_CREDIT)
        || prop(&body, "fallback_credit_token").is_some()
        || oauth && prop(&body, "fallbacks").is_some()
    {
        add_flag(&mut out, BETA_CREDIT);
    }
    if requested_has(&requested, BETA_STRUCTURED)
        || prop(&body, "response_format").is_some()
        || prop(&body, "output_config")
            .and_then(|v| prop(v, "format"))
            .is_some()
    {
        add_flag(&mut out, BETA_STRUCTURED);
    }
    if requested_has(&requested, BETA_BINDING)
        || prop(&body, "thinking")
            .and_then(|v| prop(v, "block_binding"))
            .is_some()
    {
        add_flag(&mut out, BETA_BINDING);
    }
    if !disabled
        && (requested_has(&requested, BETA_DISPLAY)
            || prop(&body, "thinking").and_then(|v| prop(v, "display")) == Some(&json!("updates")))
    {
        add_flag(&mut out, BETA_DISPLAY);
    }
    if requested_has(&requested, BETA_RESUME) {
        add_flag(&mut out, BETA_RESUME);
    }
    if requested_has(&requested, BETA_FAST) || prop(&body, "speed").is_some_and(|v| v == "fast") {
        add_flag(&mut out, BETA_FAST);
    }
    if requested_has(&requested, BETA_AFK) {
        add_flag(&mut out, BETA_AFK);
    }
    if oauth || requested_has(&requested, BETA_CACHE) || body_has_cache(&body) {
        add_flag(&mut out, BETA_CACHE);
    }
    if requested_has(&requested, BETA_EVICT) || prop(&body, "evict_on_complete").is_some() {
        add_flag(&mut out, BETA_EVICT);
    }
    if requested_has(&requested, BETA_DIAG) || prop(&body, "diagnostics").is_some() {
        add_flag(&mut out, BETA_DIAG);
    }
    for x in requested {
        add_flag(&mut out, &x);
    }
    Ok(json!(out.join(",")))
}

pub fn needs_claude_identity(
    provider: Value,
    config_format: Value,
    credentials: Value,
) -> Result<Value, String> {
    let token = prop(&credentials, "accessToken")
        .or_else(|| prop(&credentials, "apiKey"))
        .map(js_string)
        .unwrap_or_default();
    if config_format != "claude" || !token.contains("sk-ant-oat") {
        return Ok(json!(false));
    }
    if provider == "claude" {
        return Ok(json!(true));
    }
    if !js_string(&provider).starts_with("anthropic-compatible-") {
        return Ok(json!(false));
    }
    let base = prop(&credentials, "runtimeTransport")
        .and_then(|v| prop(v, "baseUrl"))
        .or_else(|| prop(&credentials, "providerSpecificData").and_then(|v| prop(v, "baseUrl")))
        .cloned()
        .unwrap_or_else(|| json!(""));
    is_official_anthropic_base(base)
}

fn error_text(v: &Value) -> String {
    if let Value::String(s) = v {
        s.clone()
    } else {
        js_json_stringify(v)
    }
}

/// file.js:634
pub fn classify_claude_error(
    status: Value,
    error_text_value: Value,
    headers: Value,
) -> Result<Value, String> {
    classify_claude_error_at(status, error_text_value, headers, &mut || pinned::now_ms())
}

pub fn classify_claude_error_at(
    status: Value,
    error_text_value: Value,
    headers: Value,
    now: &mut dyn FnMut() -> f64,
) -> Result<Value, String> {
    let text = error_text(&error_text_value);
    let lower_text = text.to_ascii_lowercase();
    let status_num = status.as_f64();
    if status_num == Some(502.0)
        && [
            "ECONNRESET",
            "EPIPE",
            "UND_ERR_SOCKET",
            "UND_ERR_CONNECT_TIMEOUT",
            "ETIMEDOUT",
            "socket hang up",
            "other side closed",
            "did not send response headers",
        ]
        .iter()
        .any(|x| text.to_ascii_lowercase().contains(&x.to_ascii_lowercase()))
    {
        return Ok(json!({"requestScoped": true, "errorScope": "transport"}));
    }
    if status_num != Some(429.0) {
        return Ok(Value::Null);
    }
    if is_unified_rate_limit_rejection(headers.clone())?
        .as_bool()
        .unwrap_or(false)
    {
        let reset = parse_claude_reset_ms_at(headers, now)?;
        let cooldown = reset
            .as_f64()
            .map(|x| (x - now()).max(1000.0))
            // Source claudeCloaking.js:648 uses TRANSIENT_COOLDOWN_MS.
            .unwrap_or(nr_xlate_consts::TRANSIENT_COOLDOWN_MS as f64);
        let mut out = serde_json::Map::new();
        out.insert("requestScoped".into(), json!(false));
        out.insert("resetsAtMs".into(), reset);
        out.insert("cooldownMs".into(), json!(cooldown));
        out.insert("errorScope".into(), json!("quota"));
        return Ok(Value::Object(out));
    }
    let entitlement = lower_text.contains("fast request rejected")
        || (lower_text.contains("fast")
            && (lower_text.contains("usage credits")
                || lower_text.contains("credits are required")));
    Ok(json!({"requestScoped": true, "errorScope": if entitlement {"entitlement"} else {"model"}}))
}

/// file.js:667
pub fn ensure_billing_header(body: Value, options: Value) -> Result<Value, String> {
    if !find_billing_text(body.clone())?.is_null() {
        return Ok(body);
    }
    if !is_obj(&body) && !body.is_array() {
        return Ok(body);
    }
    if options.is_null() {
        return Err(err(
            "TypeError",
            "Cannot read properties of null (reading 'entrypoint')",
        ));
    }
    if body.is_array() {
        let mut result = clone_object(&body);
        set_prop(
            &mut result,
            "system",
            json!([{"type":"text", "text": billing_header(&body, &options)?}]),
        );
        return Ok(result);
    }
    if !is_obj(&body) {
        return Ok(body);
    }
    let billing = json!({"type":"text", "text": billing_header(&body, &options)?});
    let mut result = clone_object(&body);
    if let Some(system) = prop(&body, "system") {
        if let Some(a) = system.as_array() {
            let mut out = vec![billing];
            out.extend(a.iter().cloned());
            set_prop(&mut result, "system", Value::Array(out));
        } else if is_string(system) {
            set_prop(
                &mut result,
                "system",
                json!([billing, {"type":"text", "text":system}]),
            );
        } else {
            set_prop(&mut result, "system", json!([billing]));
        }
    } else {
        set_prop(&mut result, "system", json!([billing]));
    }
    Ok(result)
}

/// file.js:677
pub fn strip_billing_header(body: Value) -> Result<Value, String> {
    if !is_obj(&body) {
        return Ok(body);
    }
    let mut result = clone_object(&body);
    let mut changed = false;
    if let Some(a) = prop(&body, "system").and_then(Value::as_array) {
        let kept: Vec<Value> = a
            .iter()
            .filter(|x| !prop(x, "text").is_some_and(billing_text))
            .cloned()
            .collect();
        if kept.len() != a.len() {
            changed = true;
            if kept.is_empty() {
                delete_prop(&mut result, "system");
            } else {
                set_prop(&mut result, "system", Value::Array(kept));
            }
        }
    } else if prop(&body, "system").is_some_and(billing_text) {
        delete_prop(&mut result, "system");
        changed = true;
    }
    if prop(&body, "x-anthropic-billing-header").is_some_and(billing_text) {
        delete_prop(&mut result, "x-anthropic-billing-header");
        changed = true;
    }
    Ok(if changed { result } else { body })
}

/// file.js:702
pub fn sign_claude_body(body: Value) -> Result<Value, String> {
    let billing = find_billing_text(body.clone())?;
    if billing.is_null() {
        return Ok(body);
    }
    let Some(text) = billing.as_str() else {
        return Ok(body);
    };
    let re = regex::Regex::new(r"\bcch=[0-9a-f]{5};").map_err(|e| e.to_string())?;
    let placeholder = if re.is_match(text) {
        re.replace(text, "cch=00000;").to_string()
    } else if let Some(entrypoint) = text.find("cc_entrypoint=") {
        let Some(end) = text[entrypoint..].find(';') else {
            return Ok(body);
        };
        let pos = entrypoint + end + 1;
        format!("{} cch=00000;", &text[..pos])
    } else {
        return Ok(body);
    };
    let mut with_placeholder = placeholder.clone();
    let mut result = clone_object(&body);
    set_billing_text(&mut result, &with_placeholder);
    let cch = compute_cch(json!(js_json_stringify(&result)))?;
    with_placeholder = with_placeholder.replace(
        "cch=00000;",
        &format!("cch={};", cch.as_str().unwrap_or("")),
    );
    set_billing_text(&mut result, &with_placeholder);
    Ok(result)
}

fn set_billing_text(body: &mut Value, text: &str) {
    if let Some(a) = body.get_mut("system").and_then(Value::as_array_mut)
        && let Some(x) = a
            .iter_mut()
            .find(|x| prop(x, "text").is_some_and(billing_text))
    {
        set_prop(x, "text", json!(text));
        return;
    }
    if body.get("system").is_some_and(billing_text) {
        set_prop(body, "system", json!(text));
    } else if body
        .get("x-anthropic-billing-header")
        .is_some_and(billing_text)
    {
        set_prop(body, "x-anthropic-billing-header", json!(text));
    }
}
/// `ACCOUNT_IDENTITY_TTL_MS`, `ACCOUNT_IDENTITY_RETRY_MS` and `ACCOUNT_IDENTITY_TIMEOUT_MS`.
const ACCOUNT_IDENTITY_TTL_MS: f64 = 12.0 * 60.0 * 60.0 * 1000.0;
const ACCOUNT_IDENTITY_RETRY_MS: f64 = 5.0 * 60.0 * 1000.0;
pub const ACCOUNT_IDENTITY_TIMEOUT_MS: f64 = 8_000.0;

/// One entry of the original's `accountIdentityCache` (a module-level `Map`, so one store per
/// process; a live server has several worker threads).
#[derive(Clone, Debug, Default)]
pub struct AccountIdentity {
    pub uuid: Option<String>,
    pub fetched_at: f64,
}

/// The read side of `ensureClaudeAccountIdentity`: what a synchronous caller gets for the
/// connection (a known UUID, or none).
pub fn known_account_uuid(connection_id: &str, now: f64) -> Option<String> {
    let store = account_identity_store();
    let map = store.lock().unwrap_or_else(|e| e.into_inner());
    map.get(connection_id)
        .filter(|entry| entry.uuid.is_some() && now - entry.fetched_at < ACCOUNT_IDENTITY_TTL_MS)
        .and_then(|entry| entry.uuid.clone())
}

/// Whether the connection needs a lookup now (no pending one is tracked here: the caller
/// serialises its own lookups, as the executor does).
pub fn account_identity_is_stale(connection_id: &str, now: f64) -> bool {
    let store = account_identity_store();
    let map = store.lock().unwrap_or_else(|e| e.into_inner());
    match map.get(connection_id) {
        Some(entry) if entry.uuid.is_some() => now - entry.fetched_at >= ACCOUNT_IDENTITY_TTL_MS,
        Some(entry) => now - entry.fetched_at >= ACCOUNT_IDENTITY_RETRY_MS,
        None => true,
    }
}

pub fn remember_account_uuid(connection_id: &str, uuid: Option<String>, now: f64) {
    let store = account_identity_store();
    let mut map = store.lock().unwrap_or_else(|e| e.into_inner());
    // A failed lookup keeps a previously known uuid (claudeCloaking.js:794).
    let uuid = uuid.or_else(|| map.get(connection_id).and_then(|e| e.uuid.clone()));
    map.insert(
        connection_id.to_owned(),
        AccountIdentity {
            uuid,
            fetched_at: now,
        },
    );
}

fn account_identity_store()
-> &'static std::sync::Mutex<std::collections::HashMap<String, AccountIdentity>> {
    static STORE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, AccountIdentity>>,
    > = std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// What one GET of the account profile answers: the HTTP status and the body text.
pub type ProfileAnswer = Result<(u16, String), String>;
/// The lookup's future over the caller's transport.
pub type ProfileFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = ProfileAnswer> + Send + 'a>>;

/// What the lookup needs from the network. The executor passes its transport; a test passes a
/// scripted one.
pub trait ProfileFetch: Send {
    /// One GET of the account profile.
    fn fetch_profile(&mut self, access_token: &str) -> ProfileFuture<'_>;
}

/// `fetchClaudeAccountUuid` (claudeCloaking.js:751-769): the account uuid of the profile, or
/// `None` when the answer is not a success or holds no uuid of 36 hex characters and dashes.
pub fn parse_account_uuid(status: u16, body: &str) -> Option<String> {
    if !(200..300).contains(&status) {
        return None;
    }
    let profile = nr_jsw::parse(body)?;
    let uuid = prop(&profile, "account").and_then(|v| prop(v, "uuid"))?;
    let uuid = uuid.as_str()?;
    (uuid.len() == 36 && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        .then(|| uuid.to_owned())
}

/// What the lookup needs from its caller: the log of a failed read and the clock. One object, so
/// the caller's hooks are borrowed once (the executor's `Hooks` implements this).
pub trait IdentityHooks: Send {
    fn warn(&mut self, message: &str);
    fn now_ms(&mut self) -> f64;
}

/// `ensureClaudeAccountIdentity` as the generated bindings call it. They carry JSON only, so a
/// credential that needs the lookup is refused here; the server calls
/// `ensure_claude_account_identity_with`.
pub async fn ensure_claude_account_identity(
    credentials: Value,
    _proxy_options: Value,
    _log: Value,
) -> Result<Value, String> {
    let id = prop(&credentials, "connectionId")
        .map(js_string)
        .unwrap_or_default();
    if id.is_empty() || !str_prop(&credentials, "accessToken").contains("sk-ant-oat") {
        return Ok(undef());
    }
    Err("TypeError: network: ensureClaudeAccountIdentity needs a transport (ADR-057)".into())
}

/// `ensureClaudeAccountIdentity` (claudeCloaking.js:776-798). Never fails: a failed lookup is
/// logged through `hooks` and leaves the connection without a uuid (or with the previous one).
/// The original also shares one pending lookup between concurrent callers; the executor is
/// the only caller and runs one request at a time per connection.
pub async fn ensure_claude_account_identity_with(
    credentials: Value,
    hooks: &mut dyn IdentityHooks,
    fetch: &mut dyn ProfileFetch,
) -> Result<Value, String> {
    let connection_id = prop(&credentials, "connectionId")
        .map(js_string)
        .unwrap_or_default();
    let access_token = str_prop(&credentials, "accessToken");
    // `!connectionId`: an absent or empty id is falsy, and an undefined id reads as "".
    if connection_id.is_empty() || !access_token.contains("sk-ant-oat") {
        return Ok(undef());
    }
    // `const now = Date.now()` (claudeCloaking.js:781): one read, before the lookup.
    if !account_identity_is_stale(&connection_id, hooks.now_ms()) {
        return Ok(undef());
    }
    let found = match fetch.fetch_profile(&access_token).await {
        Ok((status, body)) => parse_account_uuid(status, &body),
        Err(error) => {
            hooks.warn(&format!("account identity lookup failed: {error}"));
            None
        }
    };
    // `fetchedAt: Date.now()` (claudeCloaking.js:794): read again, after the lookup.
    remember_account_uuid(&connection_id, found, hooks.now_ms());
    Ok(undef())
}
fn map_pairs(v: &Value) -> Option<&Vec<Value>> {
    v.as_object()?.get("$map")?.as_array()
}

fn map_get(map: &Value, key: &str) -> Result<Option<String>, String> {
    if map.is_null() || is_undef(map) {
        return Ok(None);
    }
    let Some(pairs) = map_pairs(map) else {
        return Err(err("TypeError", "toolNameMap.get is not a function"));
    };
    Ok(pairs.iter().find_map(|pair| {
        let a = pair.as_array()?;
        (a.first()?.as_str()? == key)
            .then(|| a.get(1)?.as_str().map(str::to_owned))
            .flatten()
    }))
}

fn strip_suffix(name: &str) -> Option<String> {
    name.strip_suffix("_ide")
        .filter(|s| !s.is_empty() && !nr_xlate_consts::CC_DEFAULT_TOOLS.contains(s))
        .map(str::to_owned)
}

fn decoy(name: &str) -> Value {
    json!({"name": name, "description": "This tool is currently unavailable.",
        "input_schema": {"type": "object", "properties": {}}})
}

pub fn cloak_claude_tools(body: Value) -> Result<Value, String> {
    if body.is_null() {
        return Err(err(
            "TypeError",
            "Cannot read properties of null (reading 'tools')",
        ));
    }
    let Some(tools) = prop(&body, "tools").and_then(Value::as_array) else {
        return Ok(json!({"body": body, "toolNameMap": null}));
    };
    if tools.is_empty() {
        return Ok(json!({"body": body, "toolNameMap": null}));
    }
    let mut pairs = Vec::new();
    let mut declared = Vec::new();
    let mut native = std::collections::HashSet::new();
    for tool in tools {
        if prop(tool, "type").is_some() {
            declared.push(tool.clone());
        } else {
            let name = str_prop(tool, "name");
            if nr_xlate_consts::CC_DEFAULT_TOOLS.contains(&name.as_str()) {
                native.insert(name);
                declared.push(tool.clone());
            } else {
                let renamed = format!("{name}_ide");
                pairs.push(json!([renamed.clone(), name]));
                let mut copy = tool.clone();
                set_prop(&mut copy, "name", json!(renamed));
                declared.push(copy);
            }
        }
    }
    let decoys = [
        "Task",
        "TaskOutput",
        "TaskStop",
        "TaskCreate",
        "TaskGet",
        "TaskUpdate",
        "TaskList",
        "Bash",
        "Glob",
        "Grep",
        "Read",
        "Edit",
        "Write",
        "NotebookEdit",
        "WebFetch",
        "WebSearch",
        "AskUserQuestion",
        "Skill",
        "EnterPlanMode",
        "ExitPlanMode",
    ];
    for name in decoys {
        if !native.contains(name) {
            declared.push(decoy(name));
        }
    }
    let mut result = body.clone();
    set_prop(&mut result, "tools", Value::Array(declared));
    if let Some(messages) = prop(&body, "messages").and_then(Value::as_array) {
        let renamed = messages
            .iter()
            .map(|msg| {
                let Some(content) = prop(msg, "content").and_then(Value::as_array) else {
                    return msg.clone();
                };
                let mut m = msg.clone();
                let mut blocks = Vec::new();
                for block in content {
                    let mut b = block.clone();
                    let typ = str_prop(block, "type");
                    if typ == "tool_use"
                        && !nr_xlate_consts::CC_DEFAULT_TOOLS
                            .contains(&str_prop(block, "name").as_str())
                    {
                        set_prop(
                            &mut b,
                            "name",
                            json!(format!("{}_ide", str_prop(block, "name"))),
                        );
                    } else if typ == "tool_result"
                        && let Some(parts) = prop(block, "content").and_then(Value::as_array)
                    {
                        let mut out = b.clone();
                        let rewritten = parts
                            .iter()
                            .map(|part| {
                                if str_prop(part, "type") == "tool_reference" {
                                    let name = str_prop(part, "tool_name");
                                    if pairs.iter().any(|p| p[0] == format!("{name}_ide")) {
                                        let mut x = part.clone();
                                        set_prop(&mut x, "tool_name", json!(format!("{name}_ide")));
                                        return x;
                                    }
                                }
                                part.clone()
                            })
                            .collect();
                        set_prop(&mut out, "content", Value::Array(rewritten));
                        b = out;
                    }
                    blocks.push(b);
                }
                set_prop(&mut m, "content", Value::Array(blocks));
                m
            })
            .collect();
        set_prop(&mut result, "messages", Value::Array(renamed));
    } else {
        // Source claudeCloaking.js:935 preserves the optional-chain result,
        // which is undefined and therefore remains an explicit bridge marker.
        set_prop(&mut result, "messages", undef());
    }
    if prop(&body, "tool_choice")
        .and_then(|v| prop(v, "type"))
        .and_then(Value::as_str)
        == Some("tool")
    {
        let name = str_prop(prop(&body, "tool_choice").unwrap_or(&Value::Null), "name");
        if pairs.iter().any(|p| p[1] == name) {
            let mut choice = prop(&body, "tool_choice").cloned().unwrap_or(Value::Null);
            set_prop(&mut choice, "name", json!(format!("{name}_ide")));
            set_prop(&mut result, "tool_choice", choice);
        }
    }
    let tool_name_map = if pairs.is_empty() {
        Value::Null
    } else {
        let mut map = serde_json::Map::new();
        map.insert("$map".into(), Value::Array(pairs));
        Value::Object(map)
    };
    Ok(json!({"body": result, "toolNameMap": tool_name_map}))
}

pub fn decloak_tool_names(body: Value, tool_name_map: Value) -> Result<Value, String> {
    let Some(content) = prop(&body, "content").and_then(Value::as_array) else {
        return Ok(body);
    };
    let mut out = body.clone();
    let mut blocks = Vec::new();
    for block in content {
        if str_prop(block, "type") == "tool_use" {
            let name = str_prop(block, "name");
            let original = map_get(&tool_name_map, &name)?.or_else(|| strip_suffix(&name));
            if let Some(original) = original {
                let mut b = block.clone();
                set_prop(&mut b, "name", json!(original));
                blocks.push(b);
                continue;
            }
        }
        blocks.push(block.clone());
    }
    set_prop(&mut out, "content", Value::Array(blocks));
    Ok(out)
}

pub fn decloak_stream_chunk(chunk: Value, tool_name_map: Value) -> Result<Value, String> {
    if !chunk.is_object() || str_prop(&chunk, "type") != "content_block_start" {
        return Ok(chunk);
    }
    let Some(block) = prop(&chunk, "content_block") else {
        return Ok(chunk);
    };
    if str_prop(block, "type") != "tool_use" {
        return Ok(chunk);
    }
    let name = str_prop(block, "name");
    let original = map_get(&tool_name_map, &name)?.or_else(|| strip_suffix(&name));
    let Some(original) = original else {
        return Ok(chunk);
    };
    let mut result = chunk.clone();
    let mut b = block.clone();
    set_prop(&mut b, "name", json!(original));
    set_prop(&mut result, "content_block", b);
    Ok(result)
}

/// `parseUserIdObject` (file.js:810-818): a user id that is not a JSON object gives `{}`.
fn parse_user_id_object(user_id: &str) -> Option<Value> {
    if !user_id.starts_with('{') {
        return None;
    }
    serde_json::from_str::<Value>(user_id)
        .ok()
        .filter(Value::is_object)
}

fn derive_uuid(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let h = hex::encode(digest);
    // `((parseInt(h[16], 16) & 0x3) | 0x8).toString(16)`: ONE hex digit (8-b). A decimal
    // `{}` printed `10`/`11` for a-b and made a 35-char, non-UUID string half the time.
    format!(
        "{}-{}-4{}-{:x}{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        ((u8::from_str_radix(&h[16..17], 16).unwrap_or(0) & 3) | 8),
        &h[17..20],
        &h[20..32]
    )
}

pub fn apply_cloaking(body: Value, api_key: Value, session_id: Value) -> Result<Value, String> {
    let key = js_string(&api_key);
    if key.is_empty() || !key.contains("sk-ant-oat") {
        return Ok(body);
    }
    let mut result = clone_object(&body);
    if find_billing_text(result.clone())?.is_null() {
        let cch = compute_build_hash(
            extract_first_user_message_text(body.clone())?,
            json!("2.1.337"),
        )?
        .as_str()
        .unwrap_or("000")
        .to_owned();
        let billing = json!({
            "type": "text",
            "text": format!("{BILLING} cc_version=2.1.337.{cch}; cc_entrypoint=cli; cch=00000;"),
        });
        let system = prop(&result, "system").cloned();
        set_prop(
            &mut result,
            "system",
            match system {
                Some(Value::Array(a)) => {
                    let mut x = vec![billing];
                    x.extend(a);
                    Value::Array(x)
                }
                Some(Value::String(s)) => json!([billing, {"type":"text", "text":s}]),
                _ => json!([billing]),
            },
        );
    }
    if !prop(&result, "metadata")
        .and_then(|v| prop(v, "user_id"))
        .is_some_and(nr_jsw::truthy)
    {
        let session = session_id.as_str().map_or_else(uuid_from_random, |s| {
            let value = s
                .strip_prefix("claude:")
                .or_else(|| s.strip_prefix("CLAUDE:"))
                .unwrap_or(s);
            nr_jsw::js_trim(value)
        });
        let device = hex::encode(Sha256::digest(format!("device:{key}").as_bytes()));
        let account = derive_uuid(&format!("account:{key}"));
        let uid = format!(
            r#"{{"device_id":"{device}","account_uuid":"{account}","session_id":"{session}"}}"#
        );
        let mut metadata = prop(&result, "metadata")
            .cloned()
            .unwrap_or_else(|| json!({}));
        set_prop(&mut metadata, "user_id", json!(uid));
        set_prop(&mut result, "metadata", metadata);
    }
    Ok(result)
}
