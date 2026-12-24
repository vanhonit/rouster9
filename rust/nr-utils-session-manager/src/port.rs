//! Port of `open-sse/utils/sessionManager.js`.
//!
//! The recorded single calls cannot show which calls share an id: that is proved by
//! `rust/testkit/session-store-diff.mjs`.
#![forbid(unsafe_code)]

mod pinned;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// `MEMORY_CONFIG.sessionTtlMs` (runtimeConfig.js:28). The source sweeps with a timer; here an
/// expired connection id is dropped when it is asked for.
const SESSION_TTL_MS: f64 = 2.0 * 60.0 * 60.0 * 1000.0;
/// The other stores are bounded by size only.
const NO_TTL: f64 = f64::INFINITY;
const MAX_SESSIONS: usize = 1000;
const MAX_ASSISTANT_SESSIONS: usize = 5000;
const MAX_CONTINUATION_SESSIONS: usize = 5000;
/// `ASSISTANT_MIN_LEN` and `ASSISTANT_CAP_LEN`, in UTF-16 units.
const ASSISTANT_LEN: usize = 50;
const MAX_SESSION_ID_LEN: usize = 256;
const HEADER_KEYS: [&str; 4] = [
    "x-session-id",
    "session-id",
    "session_id",
    "x-amp-thread-id",
];

struct Entry {
    id: String,
    last_used: f64,
    order: u64,
}

/// A JavaScript `Map` used as a bounded cache: a full store drops its first key.
struct Store {
    entries: HashMap<String, Entry>,
    order: BTreeMap<u64, String>,
    next: u64,
    capacity: usize,
}

impl Store {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: BTreeMap::new(),
            next: 0,
            capacity,
        }
    }

    /// The id under `key`, marked as used now. An expired one is dropped.
    fn get(&mut self, key: &str, ttl_ms: f64) -> Option<String> {
        let now = pinned::now_ms();
        let entry = self.entries.get_mut(key)?;
        if now - entry.last_used > ttl_ms {
            let order = entry.order;
            self.order.remove(&order);
            self.entries.remove(key);
            return None;
        }
        entry.last_used = now;
        Some(entry.id.clone())
    }

    /// Adds a key that is not in the store.
    fn insert(&mut self, key: &str, id: String) {
        if self.entries.len() >= self.capacity
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.entries.remove(&oldest);
        }
        let order = self.next;
        self.next += 1;
        self.order.insert(order, key.to_owned());
        let last_used = pinned::now_ms();
        let entry = Entry {
            id,
            last_used,
            order,
        };
        self.entries.insert(key.to_owned(), entry);
    }

    fn move_to_end(&mut self, key: &str) {
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        self.order.remove(&entry.order);
        entry.order = self.next;
        self.order.insert(entry.order, key.to_owned());
        self.next += 1;
    }

    fn get_or_create(&mut self, key: &str, ttl_ms: f64, make: fn() -> String) -> String {
        if let Some(id) = self.get(key, ttl_ms) {
            return id;
        }
        let id = make();
        self.insert(key, id.clone());
        id
    }
}

// One store per process, as a module-level `Map`: the server answers on several threads.
static RUNTIME: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store::new(MAX_SESSIONS)));
static ASSISTANT: LazyLock<Mutex<Store>> =
    LazyLock::new(|| Mutex::new(Store::new(MAX_ASSISTANT_SESSIONS)));
static CONTINUATIONS: LazyLock<Mutex<Store>> =
    LazyLock::new(|| Mutex::new(Store::new(MAX_CONTINUATION_SESSIONS)));

/// Held over the lookup and the insert: two requests at the same moment get the same id.
fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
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

/// `value || ""` inside a template string.
fn or_empty(value: &Value) -> String {
    if nr_jsw::truthy(value) {
        nr_jsw::to_string(value)
    } else {
        String::new()
    }
}

/// `normalizeSessionId`
fn text(v: &Value) -> Option<String> {
    let trimmed = nr_jsw::trim(v.as_str()?);
    let units = trimmed.encode_utf16().count();
    (units > 0 && units <= MAX_SESSION_ID_LEN).then(|| trimmed.to_owned())
}

/// `crypto.randomUUID()`
fn uuid() -> String {
    let mut bytes = [0u8; 16];
    for byte in &mut bytes {
        *byte = (pinned::random() * 256.0).floor() as u8;
    }
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let mut id = hex::encode(bytes);
    for dash in [20, 16, 12, 8] {
        id.insert(dash, '-');
    }
    id
}

/// `generateBinaryStyleId`
fn generated() -> String {
    format!("{}{}", uuid(), pinned::now_ms() as i64)
}

/// `headerValue`
fn header(h: &Value, k: &str) -> Option<String> {
    let first = prop(h, k);
    if !first.is_null() && !is_undefined(&first) {
        return text(&first);
    }
    text(&prop(h, &k.to_lowercase()))
}

fn body_session(b: &Value) -> Option<String> {
    ["prompt_cache_key", "session_id", "conversation_id"]
        .iter()
        .find_map(|k| text(&prop(b, k)))
}

/// `extractClaudeCodeSession`: `/_session_([a-f0-9-]+)$/` on the raw user id, or its JSON form.
fn claude_code_session(user_id: &Value) -> Option<String> {
    let user_id = user_id.as_str()?;
    if let Some((_, session)) = user_id.rsplit_once("_session_") {
        let allowed = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f' | b'-');
        if !session.is_empty() && session.bytes().all(allowed) {
            return Some(session.to_owned());
        }
    }
    if !user_id.starts_with('{') {
        return None;
    }
    text(&prop(&nr_jsw::parse(user_id)?, "session_id"))
}

/// `extractAntigravitySession`: the envelope's session, else `/^[a-z]+\/([0-9a-f-]{36})\//i`.
fn antigravity(b: &Value) -> Option<String> {
    let session = prop(&prop(b, "request"), "sessionId");
    if !session.is_null() && !is_undefined(&session) && session != "" {
        return text(&Value::String(nr_jsw::to_string(&session)));
    }
    let request_id = prop(b, "requestId");
    let mut parts = request_id.as_str()?.split('/');
    let (kind, id) = (parts.next()?, parts.next()?);
    parts.next()?;
    let kind_ok = !kind.is_empty() && kind.bytes().all(|c| c.is_ascii_alphabetic());
    let id_ok = id.len() == 36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-');
    (kind_ok && id_ok).then(|| id.to_owned())
}

/// `extractClientSessionId`
fn client(h: &Value, b: &Value, scope: &str) -> Option<String> {
    let user_id = prop(&prop(b, "metadata"), "user_id");
    let claude = claude_code_session(&user_id).or_else(|| header(h, "x-claude-code-session-id"));
    if let Some(session) = claude {
        return Some(format!("claude:{session}"));
    }
    if let Some(session) = antigravity(b) {
        return Some(format!("antigravity:{session}"));
    }
    if let Some(session) = HEADER_KEYS.iter().find_map(|k| header(h, k)) {
        return Some(session);
    }
    // Kiro uses neither the client request id nor the user id as a session id.
    if scope == "kiro" {
        return body_session(b);
    }
    header(h, "x-client-request-id")
        .or_else(|| body_session(b))
        .or_else(|| text(&user_id))
}

/// `c?.text || c?.output || ""`
fn part_text(part: &Value) -> String {
    let value = prop(part, "text");
    if nr_jsw::truthy(&value) {
        return nr_jsw::to_string(&value);
    }
    or_empty(&prop(part, "output"))
}

/// `accumulateAssistantText`
fn assistant_text(b: &Value) -> String {
    let messages = prop(b, "messages");
    let items = if messages.is_array() {
        messages
    } else {
        prop(b, "input")
    };
    let mut out = String::new();
    for item in items.as_array().into_iter().flatten() {
        if prop(item, "role") != "assistant" {
            continue;
        }
        match prop(item, "content") {
            Value::String(content) => out.push_str(&content),
            Value::Array(parts) => out.extend(parts.iter().map(part_text)),
            _ => {}
        }
        if out.encode_utf16().count() >= ASSISTANT_LEN {
            break;
        }
    }
    out
}

/// `assistantTextSessionId`: the scope holds the connection, so accounts never share an id.
fn assistant_session(scope: &str, connection_id: &Value, body: &Value) -> Option<String> {
    let text = assistant_text(body);
    let units: Vec<u16> = text.encode_utf16().take(ASSISTANT_LEN).collect();
    if units.len() < ASSISTANT_LEN {
        return None;
    }
    let connection = or_empty(connection_id);
    let start = String::from_utf16_lossy(&units);
    let hash = Sha256::digest(format!("{scope}:{connection}:{start}"));
    let key = hex::encode(&hash[..8]);
    Some(lock(&ASSISTANT).get_or_create(&key, NO_TTL, generated))
}

fn options(v: &Value) -> Result<Map<String, Value>, String> {
    if v.is_null() {
        return Err("TypeError: Cannot destructure property 'headers' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    Ok(v.as_object().cloned().unwrap_or_default())
}

/// `deriveSessionId` (sessionManager.js:45-66)
pub fn derive_session_id(connection_id: Value) -> Result<Value, String> {
    if !nr_jsw::truthy(&connection_id) {
        return Ok(generated().into());
    }
    let key = nr_jsw::to_string(&connection_id);
    let id = lock(&RUNTIME).get_or_create(&key, SESSION_TTL_MS, generated);
    Ok(id.into())
}

/// Resolve an explicit or assistant-derived session before the connection fallback.
pub fn conversation_session(
    headers: &Value,
    body: &Value,
    connection: &Value,
    scope: &str,
) -> Option<String> {
    client(headers, body, scope).or_else(|| {
        if scope == "kiro" {
            None
        } else {
            assistant_session(scope, connection, body)
        }
    })
}

/// `resolveSessionIdentity` (sessionManager.js:212-220)
pub fn resolve_session_identity(arg: Value) -> Result<Value, String> {
    let o = options(&arg)?;
    let option = |key: &str| o.get(key).cloned().unwrap_or_else(undefined);
    let stable = |id: String| Ok(json!({"sessionId": id, "ephemeral": false}));
    let scope = o.get("scope").and_then(Value::as_str).unwrap_or("");
    let (body, connection) = (option("body"), option("connectionId"));
    if let Some(id) = client(&option("headers"), &body, scope) {
        return stable(id);
    }
    if scope != "kiro"
        && let Some(id) = assistant_session(scope, &connection, &body)
    {
        return stable(id);
    }
    if let Some(id) = text(&option("workspaceId")) {
        return stable(id);
    }
    if scope == "kiro" {
        return Ok(json!({"sessionId": generated(), "ephemeral": true}));
    }
    Ok(json!({"sessionId": derive_session_id(connection)?, "ephemeral": false}))
}

/// `resolveSessionId` (sessionManager.js:223-225)
pub fn resolve_session_id(v: Value) -> Result<Value, String> {
    Ok(prop(&resolve_session_identity(v)?, "sessionId"))
}

/// `resolveContinuationId` (sessionManager.js:227-243)
pub fn resolve_continuation_id(v: Value) -> Result<Value, String> {
    if v.is_null() {
        return Err("TypeError: Cannot destructure property 'sessionId' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    if nr_jsw::truthy(&prop(&v, "ephemeral")) {
        return Ok(uuid().into());
    }
    let key = format!(
        "{}:{}:{}",
        or_empty(&prop(&v, "scope")),
        or_empty(&prop(&v, "connectionId")),
        or_empty(&prop(&v, "sessionId"))
    );
    let mut store = lock(&CONTINUATIONS);
    let id = store.get_or_create(&key, NO_TTL, uuid);
    store.move_to_end(&key);
    Ok(id.into())
}

/// `captureSessionId` (sessionManager.js:246-248)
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

/// `toNumericSessionId` (sessionManager.js:252-259)
pub fn to_numeric_session_id(v: Value) -> Result<Value, String> {
    let Some(id) = text(&v) else {
        return Ok(Value::Null);
    };
    let digits = id.strip_prefix('-').unwrap_or(&id);
    if !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) {
        return Ok(id.into());
    }
    let hash = Sha256::digest(id.as_bytes());
    let number = hash[..8]
        .iter()
        .fold(0u64, |n, byte| (n << 8) | u64::from(*byte));
    Ok(format!("-{}", number & 0x7fff_ffff_ffff_ffff).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(connection: &str) -> Value {
        let content = "s".repeat(60);
        json!({
            "scope": "codex",
            "connectionId": connection,
            "body": {"input": [{"role": "assistant", "content": content}]},
        })
    }

    #[test]
    fn accounts_never_share_an_assistant_session() {
        let first = resolve_session_id(assistant("share-a"));
        assert_ne!(first, resolve_session_id(assistant("share-b")));
        assert_eq!(first, resolve_session_id(assistant("share-a")));
    }

    #[test]
    fn threads_at_the_same_moment_get_one_id() {
        let threads: Vec<_> = (0..8)
            .map(|_| std::thread::spawn(|| derive_session_id(json!("race"))))
            .collect();
        let ids: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert!(ids.iter().all(|id| *id == ids[0]));
    }

    #[test]
    fn an_old_session_expires_and_the_first_key_leaves_a_full_store() {
        let mut store = Store::new(2);
        for key in ["one", "two", "three"] {
            store.insert(key, key.to_owned());
        }
        assert_eq!(store.get("one", SESSION_TTL_MS), None);
        assert_eq!(store.get("two", SESSION_TTL_MS).as_deref(), Some("two"));
        store.entries.get_mut("two").unwrap().last_used -= SESSION_TTL_MS + 60_000.0;
        assert_eq!(store.get("two", SESSION_TTL_MS), None);
        assert_eq!(store.order.len(), store.entries.len());
    }

    #[test]
    fn only_digits_are_already_numeric() {
        let same = |id: &str| to_numeric_session_id(json!(id)) == Ok(json!(id));
        assert!(same("-12") && same(&"9".repeat(60)));
        assert!(!same("+12") && !same("-"));
    }
}
