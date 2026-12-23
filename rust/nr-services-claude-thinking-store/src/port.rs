//! Rust port of `open-sse/services/claudeThinkingStore.js`.
//!
//! The store is one per process, as the module-level Maps of the source are: a turn is stored on
//! one worker thread and restored on another. `remember_claude_signatures` and
//! `forget_claude_thinking` answer `undefined` in the source, so the bridge keeps them in
//! JavaScript; they and the recovery are proved by the multi-call scenarios of
//! rust/testkit/f2-exec-diff.mjs. Memory only: nothing here is persisted or logged.
#![forbid(unsafe_code)]

mod pinned;

use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

const TTL_MS: f64 = 3_600_000.0;
const MAX_ENTRIES: usize = 1000;
const MAX_ENTRY_CHARS: usize = 2 * 1024 * 1024;
const MAX_TOTAL_CHARS: usize = 64 * 1024 * 1024;
const SEEN_TTL_MS: f64 = 43_200_000.0;
const MAX_SEEN: usize = 50_000;

#[derive(Clone)]
struct Segment {
    tool_use_id: String,
    blocks: Vec<Value>,
}

struct Entry {
    tool_use_id: String,
    key: String,
    segments: Vec<Segment>,
    size: usize,
    expires_at: f64,
}

/// A JS Map from a signature key to its expiry: `order` holds the insertion order.
#[derive(Default)]
struct Seen {
    next: u64,
    order: BTreeMap<u64, String>,
    expiry: HashMap<String, (u64, f64)>,
}

impl Seen {
    /// `seenSignatures.delete(key); seenSignatures.set(key, expiresAt)`: moves it to the end.
    fn put(&mut self, key: String, expires_at: f64) {
        if let Some((old, _)) = self.expiry.remove(&key) {
            self.order.remove(&old);
        }
        self.order.insert(self.next, key.clone());
        self.expiry.insert(key, (self.next, expires_at));
        self.next += 1;
    }

    /// file.js:159-162: drop from the oldest until one is live and the bound holds.
    fn evict(&mut self, now: f64) {
        while let Some((&at, key)) = self.order.first_key_value() {
            let live = self
                .expiry
                .get(key)
                .is_some_and(|(_, expiry)| *expiry > now);
            if live && self.expiry.len() <= MAX_SEEN {
                break;
            }
            if let Some(key) = self.order.remove(&at) {
                self.expiry.remove(&key);
            }
        }
    }
}

#[derive(Default)]
struct Store {
    /// In insertion order, as the source's Map.
    entries: Vec<Entry>,
    total_chars: usize,
    seen: Seen,
}

impl Store {
    fn find(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.tool_use_id == id)
    }

    fn remove(&mut self, id: &str) {
        if let Some(at) = self.entries.iter().position(|e| e.tool_use_id == id) {
            self.total_chars -= self.entries.remove(at).size;
        }
    }

    fn prune(&mut self, now: f64) {
        self.entries.retain(|entry| entry.expires_at > now);
        self.total_chars = self.entries.iter().map(|entry| entry.size).sum();
        let mut drop = 0;
        while self.entries.len() - drop > MAX_ENTRIES || self.total_chars > MAX_TOTAL_CHARS {
            let Some(oldest) = self.entries.get(drop) else {
                break;
            };
            self.total_chars -= oldest.size;
            drop += 1;
        }
        self.entries.drain(..drop);
    }

    /// `storedOwner(block)`: the first tool_use id whose stored turn holds this signed block.
    fn owner(&self, block: &Value) -> Option<String> {
        let block = replayable(block)?;
        let kind = prop(&block, "type");
        let field = if kind == "thinking" {
            "signature"
        } else {
            "data"
        };
        let same = |stored: &Value| {
            prop(stored, "type") == kind && prop(stored, field) == prop(&block, field)
        };
        self.entries
            .iter()
            .find(|entry| entry.segments.iter().any(|s| s.blocks.iter().any(same)))
            .map(|entry| entry.tool_use_id.clone())
    }

    fn forget(&mut self, ids: &[String]) {
        let doomed: HashSet<String> = ids
            .iter()
            .filter_map(|id| self.find(id))
            .flat_map(|entry| entry.segments.iter().map(|s| s.tool_use_id.clone()))
            .collect();
        for id in &doomed {
            self.remove(id);
        }
    }
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Mutex::default);

fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A pattern written in this file; one that does not compile matches nothing.
fn pattern(text: &str) -> Option<Regex> {
    Regex::new(text).ok()
}

static MODEL_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"[\s\x{FEFF}]*(?:\([^()]*\)|\[[^\[\]]*\])[\s\x{FEFF}]*$"));
static MODEL_DATE: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"-[0-9]{8}$"));
/// file.js:185-188 `THINKING_REJECTED_RE`.
static THINKING_REJECTED: LazyLock<[Option<Regex>; 2]> = LazyLock::new(|| {
    [
        pattern(concat!(
            r#"(?i)invalid\s+[`'"]?signature[`'"]?\s+in\s+"#,
            r#"[`'"]?thinking[`'"]?\s+block"#
        )),
        pattern(concat!(
            r#"(?i)thinking[`'"]?\s+or\s+[`'"]?redacted_thinking[`'"]?\s+blocks\s+in\s+the\s+"#,
            r"latest\s+assistant\s+message\s+cannot\s+be\s+modified"
        )),
    ]
});

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(value, key)
}

fn js_string(value: &Value) -> String {
    nr_jsw::to_string(value)
}

fn strip(pattern: &Option<Regex>, text: &str) -> String {
    match pattern {
        Some(pattern) => pattern.replace(text, "").into_owned(),
        None => text.to_owned(),
    }
}

fn normalize_model(value: &Value) -> String {
    let Some(model) = value.as_str() else {
        return String::new();
    };
    let model = model
        .trim_matches(|c: char| c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}'))
        .to_lowercase();
    let leaf = model.rsplit('/').next().unwrap_or("");
    strip(&MODEL_DATE, &strip(&MODEL_SUFFIX, leaf))
}

fn binding_key(value: &Value) -> Option<String> {
    let provider = prop(value, "provider");
    let model = normalize_model(&prop(value, "model"));
    let connection = prop(value, "connectionId");
    if !nr_jsw::truthy(&provider) || model.is_empty() || !nr_jsw::truthy(&connection) {
        return None;
    }
    Some(format!(
        "{}\0{}\0{}",
        js_string(&provider),
        model,
        js_string(&connection)
    ))
}

fn replayable(block: &Value) -> Option<Value> {
    let kind = prop(block, "type");
    let signed = |key: &str| Some(prop(block, key)).filter(|v| v.is_string() && nr_jsw::truthy(v));
    match kind.as_str() {
        Some("thinking") => {
            let signature = signed("signature")?;
            let thinking = Some(prop(block, "thinking"))
                .filter(Value::is_string)
                .unwrap_or_else(|| json!(""));
            Some(json!({"type": "thinking", "thinking": thinking, "signature": signature}))
        }
        Some("redacted_thinking") => {
            Some(json!({"type": "redacted_thinking", "data": signed("data")?}))
        }
        _ => None,
    }
}

fn size_of(block: &Value) -> usize {
    let length = |key: &str| {
        prop(block, key)
            .as_str()
            .map_or(0, |text| text.encode_utf16().count())
    };
    if prop(block, "type") == "thinking" {
        length("thinking") + length("signature")
    } else {
        length("data")
    }
}

fn collect(content: &[Value]) -> Option<(Vec<Segment>, usize)> {
    let mut segments = Vec::new();
    let mut pending = Vec::new();
    let mut size = 0;
    for block in content {
        match prop(block, "type").as_str() {
            Some("thinking") | Some("redacted_thinking") => {
                let copy = replayable(block)?;
                size += size_of(&copy);
                pending.push(copy);
            }
            Some("tool_use") => {
                let id = prop(block, "id");
                if let Some(id) = id.as_str().filter(|id| !id.is_empty()) {
                    segments.push(Segment {
                        tool_use_id: id.to_owned(),
                        blocks: std::mem::take(&mut pending),
                    });
                }
            }
            _ => {}
        }
    }
    if segments.is_empty() || !pending.is_empty() || size == 0 || size > MAX_ENTRY_CHARS {
        return None;
    }
    Some((segments, size))
}

/// The TypeError of destructuring a `null` argument.
fn refuse_null(arg: &Value, first: &str) -> Result<(), String> {
    if arg.is_null() {
        return Err(format!(
            "TypeError: Cannot destructure property '{first}' of 'object null' as it is null."
        ));
    }
    Ok(())
}

/// file.js:98-111
pub fn store_claude_thinking(arg0: Value) -> Result<Value, String> {
    refuse_null(&arg0, "content")?;
    let content = prop(&arg0, "content");
    let (Some(content), Some(key)) = (content.as_array(), binding_key(&arg0)) else {
        return Ok(json!(false));
    };
    let Some((segments, size)) = collect(content) else {
        return Ok(json!(false));
    };
    let now = pinned::now_ms();
    let mut store = store();
    for segment in &segments {
        store.remove(&segment.tool_use_id);
        store.total_chars += size;
        store.entries.push(Entry {
            tool_use_id: segment.tool_use_id.clone(),
            key: key.clone(),
            segments: segments.clone(),
            size,
            expires_at: now + TTL_MS,
        });
    }
    store.prune(now);
    Ok(json!(true))
}

/// file.js:118-128
pub fn restore_claude_thinking(arg0: Value) -> Result<Value, String> {
    refuse_null(&arg0, "toolUseIds")?;
    let ids = prop(&arg0, "toolUseIds");
    let (Some(ids), Some(key)) = (ids.as_array(), binding_key(&arg0)) else {
        return Ok(Value::Null);
    };
    if ids.is_empty() {
        return Ok(Value::Null);
    }
    let mut store = store();
    store.prune(pinned::now_ms());
    let found = ids
        .iter()
        .filter_map(Value::as_str)
        .find_map(|id| store.find(id));
    Ok(match found {
        Some(entry) if entry.key == key => entry
            .segments
            .iter()
            .map(|s| json!({"toolUseId": s.tool_use_id, "blocks": s.blocks}))
            .collect(),
        _ => Value::Null,
    })
}

/// file.js:131-139
pub fn forget_claude_thinking(tool_use_ids: &[String]) {
    store().forget(tool_use_ids);
}

/// file.js:141-145
fn seen_key(value: &Value, signature: &Value) -> Option<String> {
    let provider = prop(value, "provider");
    let model = normalize_model(&prop(value, "model"));
    let signature = signature.as_str().filter(|text| !text.is_empty())?;
    if !nr_jsw::truthy(&provider) || model.is_empty() {
        return None;
    }
    let digest = hex::encode(Sha256::digest(signature.as_bytes()));
    Some(format!("{}\0{model}\0{digest}", js_string(&provider)))
}

/// file.js:148-163: `value` is `{ content, provider, model }`.
pub fn remember_claude_signatures(value: &Value) {
    let content = prop(value, "content");
    let Some(content) = content.as_array() else {
        return;
    };
    let now = pinned::now_ms();
    let mut store = store();
    for block in content {
        if prop(block, "type") == "thinking"
            && let Some(key) = seen_key(value, &prop(block, "signature"))
        {
            store.seen.put(key, now + SEEN_TTL_MS);
        }
    }
    store.seen.evict(now);
}

/// file.js:166-170
pub fn is_known_claude_signature(arg0: Value) -> Result<Value, String> {
    refuse_null(&arg0, "signature")?;
    let Some(key) = seen_key(&arg0, &prop(&arg0, "signature")) else {
        return Ok(json!(false));
    };
    let expiry = store().seen.expiry.get(&key).map(|(_, expiry)| *expiry);
    Ok(json!(
        expiry.is_some_and(|expiry| expiry > pinned::now_ms())
    ))
}

/// The guard of file.js:196: only then does the source read the error response.
pub fn thinking_recovery_possible(body: &Value) -> bool {
    prop(body, "messages").is_array() && !store().entries.is_empty()
}

/// file.js:197-216 on the text of the error response: the body to resend, without the blocks
/// this store restored, or `None` when the error is not ours to fix.
pub fn thinking_recovery_body(error_text: &str, body: &Value) -> Option<Value> {
    if !thinking_recovery_possible(body)
        || !THINKING_REJECTED
            .iter()
            .flatten()
            .any(|re| re.is_match(error_text))
    {
        return None;
    }
    let mut store = store();
    let mut owners = Vec::new();
    let mut out = body.clone();
    for message in out.get_mut("messages")?.as_array_mut()? {
        if prop(message, "role") != "assistant" {
            continue;
        }
        if let Some(content) = message.get_mut("content").and_then(Value::as_array_mut) {
            content.retain(|block| match store.owner(block) {
                Some(owner) => {
                    owners.push(owner);
                    false
                }
                None => true,
            });
        }
    }
    if owners.is_empty() {
        return None;
    }
    store.forget(&owners);
    Some(out)
}

/// file.js:195-217 as the bridge calls it. A `Response` does not cross the bridge, and the
/// recorded calls have an empty store, where the source answers `null` before reading it. The
/// executor calls [`thinking_recovery_body`] with the text it read.
pub async fn build_thinking_recovery_body(_response: Value, _body: Value) -> Result<Value, String> {
    Ok(Value::Null)
}

/// file.js:225-227
pub fn get_claude_thinking_store_size() -> Result<Value, String> {
    Ok(json!(store().entries.len()))
}
