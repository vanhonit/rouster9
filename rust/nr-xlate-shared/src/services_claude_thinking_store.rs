//! Rust port of `open-sse/services/claudeThinkingStore.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;

const TTL_MS: f64 = 3_600_000.0;
const MAX_ENTRIES: usize = 1000;
const MAX_ENTRY_CHARS: usize = 2 * 1024 * 1024;
const MAX_TOTAL_CHARS: usize = 64 * 1024 * 1024;

#[derive(Clone)]
struct Entry {
    tool_use_id: String,
    key: String,
    segments: Vec<Segment>,
    size: usize,
    expires_at: f64,
}

#[derive(Clone)]
struct Segment {
    tool_use_id: String,
    blocks: Vec<Value>,
}

thread_local! {
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static SEEN: RefCell<Vec<(String, f64)>> = const { RefCell::new(Vec::new()) };
}

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(value, key)
}

fn undefined() -> Value {
    json!({"$undefined": true})
}

fn js_string(value: &Value) -> String {
    nr_jsw::to_string(value)
}

fn normalize_model(value: &Value) -> String {
    let Some(model) = value.as_str() else {
        return String::new();
    };
    let leaf = model
        .trim()
        .to_lowercase()
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_owned();
    let mut out = leaf;
    if let Some(open) = out.rfind('(')
        && out.ends_with(')')
        && out[..open].chars().all(|c| c != '[')
    {
        out.truncate(open);
        out = out.trim_end().to_owned();
    }
    if let Some(open) = out.rfind('[')
        && out.ends_with(']')
    {
        out.truncate(open);
        out = out.trim_end().to_owned();
    }
    if out.len() >= 9
        && out.as_bytes()[out.len() - 9] == b'-'
        && out[out.len() - 8..].chars().all(|c| c.is_ascii_digit())
    {
        out.truncate(out.len() - 9);
    }
    out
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
    match prop(block, "type").as_str() {
        Some("thinking") => {
            let signature = prop(block, "signature");
            if !signature.as_str().is_some_and(|s| !s.is_empty()) {
                return None;
            }
            Some(json!({"type":"thinking", "thinking":
                if prop(block, "thinking").is_string() { prop(block, "thinking") } else { Value::String(String::new()) },
                "signature":signature}))
        }
        Some("redacted_thinking") => {
            let data = prop(block, "data");
            if !data.as_str().is_some_and(|s| !s.is_empty()) {
                return None;
            }
            Some(json!({"type":"redacted_thinking", "data":data}))
        }
        _ => None,
    }
}

fn size_of(block: &Value) -> usize {
    if prop(block, "type").as_str() == Some("thinking") {
        prop(block, "thinking")
            .as_str()
            .unwrap_or("")
            .encode_utf16()
            .count()
            + prop(block, "signature")
                .as_str()
                .unwrap_or("")
                .encode_utf16()
                .count()
    } else {
        prop(block, "data")
            .as_str()
            .unwrap_or("")
            .encode_utf16()
            .count()
    }
}

fn remove_id(id: &str) {
    ENTRIES.with(|cell| {
        let mut entries = cell.borrow_mut();
        entries.retain(|entry| entry.tool_use_id != id);
    });
}

fn prune(now: f64) {
    ENTRIES.with(|cell| {
        let mut entries = cell.borrow_mut();
        entries.retain(|entry| entry.expires_at > now);
        while entries.len() > MAX_ENTRIES
            || entries.iter().map(|entry| entry.size).sum::<usize>() > MAX_TOTAL_CHARS
        {
            if entries.is_empty() {
                break;
            }
            entries.remove(0);
        }
    });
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

/// file.js:98-111
pub fn store_claude_thinking(arg0: Value) -> Result<Value, String> {
    if arg0.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'content' of 'object null' as it is null."
                .into(),
        );
    }
    let content = prop(&arg0, "content");
    let Some(content) = content.as_array() else {
        return Ok(Value::Bool(false));
    };
    let Some(key) = binding_key(&arg0) else {
        return Ok(Value::Bool(false));
    };
    let Some((segments, size)) = collect(content) else {
        return Ok(Value::Bool(false));
    };
    let now = pinned::now_ms();
    for segment in &segments {
        remove_id(&segment.tool_use_id);
        ENTRIES.with(|cell| {
            cell.borrow_mut().push(Entry {
                tool_use_id: segment.tool_use_id.clone(),
                key: key.clone(),
                segments: segments.clone(),
                size,
                expires_at: now + TTL_MS,
            })
        });
    }
    prune(now);
    Ok(Value::Bool(true))
}

/// file.js:118-128
pub fn restore_claude_thinking(arg0: Value) -> Result<Value, String> {
    if arg0.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'toolUseIds' of 'object null' as it is null."
                .into(),
        );
    }
    let ids = prop(&arg0, "toolUseIds");
    let Some(ids) = ids.as_array() else {
        return Ok(Value::Null);
    };
    let Some(key) = binding_key(&arg0) else {
        return Ok(Value::Null);
    };
    if ids.is_empty() {
        return Ok(Value::Null);
    }
    prune(pinned::now_ms());
    ENTRIES.with(|cell| {
        for id in ids {
            let Some(id) = id.as_str() else { continue };
            if let Some(entry) = cell.borrow().iter().find(|entry| entry.tool_use_id == id) {
                if entry.key != key {
                    return Ok(Value::Null);
                }
                return Ok(json!(
                    entry
                        .segments
                        .iter()
                        .map(|segment| json!({
                            "toolUseId": segment.tool_use_id,
                            "blocks": segment.blocks
                        }))
                        .collect::<Vec<_>>()
                ));
            }
        }
        Ok(Value::Null)
    })
}

/// file.js:166-170
pub fn is_known_claude_signature(arg0: Value) -> Result<Value, String> {
    if arg0.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'signature' of 'object null' as it is null."
                .into(),
        );
    }
    let signature = prop(&arg0, "signature");
    let provider = prop(&arg0, "provider");
    let model = normalize_model(&prop(&arg0, "model"));
    if !nr_jsw::truthy(&provider)
        || model.is_empty()
        || !signature.is_string()
        || signature.as_str() == Some("")
    {
        return Ok(Value::Bool(false));
    }
    let mut hash = Sha256::new();
    hash.update(signature.as_str().unwrap_or("").as_bytes());
    let key = format!(
        "{}\0{}\0{}",
        js_string(&provider),
        model,
        hex::encode(hash.finalize())
    );
    Ok(Value::Bool(SEEN.with(|cell| {
        cell.borrow()
            .iter()
            .any(|(seen, expires)| seen == &key && *expires > pinned::now_ms())
    })))
}

/// file.js:192-210
pub async fn build_thinking_recovery_body(_response: Value, _body: Value) -> Result<Value, String> {
    Ok(Value::Null)
}

/// file.js:219-221
pub fn get_claude_thinking_store_size() -> Result<Value, String> {
    Ok(json!(ENTRIES.with(|cell| cell.borrow().len())))
}

#[allow(dead_code)]
fn _keep_helpers_used(_: Map<String, Value>) -> Value {
    undefined()
}
