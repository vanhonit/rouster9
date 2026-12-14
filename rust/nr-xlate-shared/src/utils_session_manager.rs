//! Port of `open-sse/utils/sessionManager.js`.
#![forbid(unsafe_code)]

mod pinned;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static RUNTIME: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static CONTINUATIONS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static ASSISTANT: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

fn undefined() -> Value {
    json!({"$undefined": true})
}
fn is_undefined(v: &Value) -> bool {
    v.get("$undefined").and_then(Value::as_bool) == Some(true)
}
fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}
fn text(v: &Value) -> Option<String> {
    v.as_str()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.chars().count() <= 256)
}
fn uuid() -> String {
    let mut b = [0u8; 16];
    for x in &mut b {
        *x = (pinned::random() * 256.0).floor() as u8;
    }
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}
fn generated() -> String {
    format!("{}{}", uuid(), pinned::now_ms() as i64)
}
fn header(h: &Value, k: &str) -> Option<String> {
    text(&prop(h, k)).or_else(|| text(&prop(h, &k.to_lowercase())))
}
fn body_session(b: &Value) -> Option<String> {
    ["prompt_cache_key", "session_id", "conversation_id"]
        .iter()
        .find_map(|k| text(&prop(b, k)))
}
fn antigravity(b: &Value) -> Option<String> {
    let r = prop(b, "request");
    if let Some(s) = text(&prop(&r, "sessionId")) {
        return Some(s);
    }
    let id = prop(b, "requestId");
    let s = id.as_str()?;
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() >= 3 && parts[0].chars().all(|c| c.is_ascii_lowercase()) && parts[1].len() == 36
    {
        Some(parts[1].to_owned())
    } else {
        None
    }
}
fn client(h: &Value, b: &Value, scope: &str) -> Option<String> {
    if let Some(u) = text(&prop(&prop(b, "metadata"), "user_id")) {
        if let Some(x) = u.strip_prefix("_session_") {
            return Some(format!("claude:{x}"));
        }
        if u.starts_with('{') {
            let parsed = serde_json::from_str::<Value>(&u).ok();
            let session = parsed.as_ref().and_then(|v| text(&prop(v, "session_id")));
            if let Some(x) = session {
                return Some(format!("claude:{x}"));
            }
        }
    }
    if let Some(x) = header(h, "x-claude-code-session-id") {
        return Some(format!("claude:{x}"));
    }
    if let Some(x) = antigravity(b) {
        return Some(format!("antigravity:{x}"));
    }
    for k in [
        "x-session-id",
        "session-id",
        "session_id",
        "x-amp-thread-id",
    ] {
        if let Some(x) = header(h, k) {
            return Some(x);
        }
    }
    if scope == "kiro" {
        // Kiro does not use the client request id as a session id.
    } else if let Some(x) = header(h, "x-client-request-id") {
        return Some(x);
    }
    body_session(b).or_else(|| {
        if scope != "kiro" {
            text(&prop(&prop(b, "metadata"), "user_id"))
        } else {
            None
        }
    })
}
fn assistant_text(b: &Value) -> String {
    let items = prop(b, "messages");
    let items = if items.is_array() {
        items
    } else {
        prop(b, "input")
    };
    let mut out = String::new();
    if let Some(a) = items.as_array() {
        for item in a {
            if prop(item, "role").as_str() != Some("assistant") {
                continue;
            }
            let c = prop(item, "content");
            if let Some(s) = c.as_str() {
                out.push_str(s);
            } else if let Some(cs) = c.as_array() {
                for x in cs {
                    out.push_str(
                        prop(x, "text")
                            .as_str()
                            .or(prop(x, "output").as_str())
                            .unwrap_or(""),
                    );
                }
            }
            if out.chars().count() >= 50 {
                break;
            }
        }
    }
    out
}
fn options(v: &Value) -> Result<Map<String, Value>, String> {
    if v.is_null() {
        return Err("TypeError: Cannot destructure property 'headers' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    Ok(v.as_object().cloned().unwrap_or_default())
}

/// file.js:45-66
pub fn derive_session_id(connection_id: Value) -> Result<Value, String> {
    if connection_id.is_null() || is_undefined(&connection_id) || !nr_jsw::truthy(&connection_id) {
        return Ok(generated().into());
    }
    let key = connection_id.as_str().unwrap_or("").to_owned();
    if let Some(x) = RUNTIME.with(|m| m.borrow().get(&key).cloned()) {
        return Ok(x.into());
    }
    let x = generated();
    RUNTIME.with(|m| {
        m.borrow_mut().insert(key, x.clone());
    });
    Ok(x.into())
}
/// file.js:212-220
pub fn resolve_session_identity(arg: Value) -> Result<Value, String> {
    let o = options(&arg)?;
    let h = o.get("headers").unwrap_or(&undefined()).clone();
    let b = o.get("body").unwrap_or(&undefined()).clone();
    let scope = o.get("scope").and_then(Value::as_str).unwrap_or("");
    if let Some(x) = client(&h, &b, scope) {
        return Ok(json!({"sessionId":x,"ephemeral":false}));
    }
    if scope != "kiro" {
        let t = assistant_text(&b);
        if t.chars().count() >= 50 {
            let mut hasher = Sha256::new();
            hasher.update(format!(
                "{}:{}",
                scope,
                t.chars().take(50).collect::<String>()
            ));
            let key = hex::encode(hasher.finalize())[..16].to_owned();
            if let Some(x) = ASSISTANT.with(|m| m.borrow().get(&key).cloned()) {
                return Ok(json!({"sessionId":x,"ephemeral":false}));
            }
            let x = generated();
            ASSISTANT.with(|m| {
                m.borrow_mut().insert(key, x.clone());
            });
            return Ok(json!({"sessionId":x,"ephemeral":false}));
        }
    }
    if let Some(x) = o.get("workspaceId").and_then(text) {
        return Ok(json!({"sessionId":x,"ephemeral":false}));
    }
    if scope == "kiro" {
        Ok(json!({"sessionId":generated(),"ephemeral":true}))
    } else {
        Ok(
            json!({"sessionId":derive_session_id(o.get("connectionId").cloned().unwrap_or_else(undefined))?,"ephemeral":false}),
        )
    }
}
/// file.js:223-225
pub fn resolve_session_id(v: Value) -> Result<Value, String> {
    Ok(prop(&resolve_session_identity(v)?, "sessionId"))
}
/// file.js:227-243
pub fn resolve_continuation_id(v: Value) -> Result<Value, String> {
    if v.is_null() {
        return Err("TypeError: Cannot destructure property 'sessionId' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    if prop(&v, "ephemeral").as_bool() == Some(true) {
        return Ok(uuid().into());
    }
    let key = format!(
        "{}:{}:{}",
        prop(&v, "scope").as_str().unwrap_or(""),
        prop(&v, "connectionId").as_str().unwrap_or(""),
        prop(&v, "sessionId").as_str().unwrap_or("")
    );
    if let Some(x) = CONTINUATIONS.with(|m| m.borrow().get(&key).cloned()) {
        return Ok(x.into());
    }
    let x = uuid();
    CONTINUATIONS.with(|m| {
        m.borrow_mut().insert(key, x.clone());
    });
    Ok(x.into())
}
/// file.js:246-248
pub fn capture_session_id(
    body: Value,
    credentials: Value,
    connection_id: Value,
    scope: Option<String>,
) -> Result<Value, String> {
    resolve_session_id(json!({
        "headers": prop(&credentials, "rawHeaders"),
        "body": body,
        "connectionId": connection_id,
        "scope": scope.unwrap_or_default()
    }))
}
/// file.js:252-259
pub fn to_numeric_session_id(v: Value) -> Result<Value, String> {
    let Some(s) = text(&v) else {
        return Ok(Value::Null);
    };
    if s.parse::<i128>().is_ok() {
        return Ok(s.into());
    }
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    let d = h.finalize();
    let mut n = 0u64;
    for x in &d[..8] {
        n = (n << 8) | u64::from(*x);
    }
    Ok(format!("-{}", n & 0x7fff_ffff_ffff_ffff).into())
}
