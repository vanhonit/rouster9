//! Rust port of `open-sse/translator/formats/claude.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

const UNDEFINED: &str = "$undefined";

fn undefined() -> Value {
    json!({UNDEFINED: true})
}
fn is_undefined(v: &Value) -> bool {
    v.get(UNDEFINED).and_then(Value::as_bool) == Some(true)
}
fn prop<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}
fn str_prop<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    prop(v, key).and_then(Value::as_str)
}
fn role(v: &Value) -> Option<&str> {
    str_prop(v, "role")
}
fn block_type(v: &Value) -> Option<&str> {
    str_prop(v, "type")
}
fn text_nonempty(v: &Value) -> bool {
    str_prop(v, "text").is_some_and(|s| !s.trim().is_empty())
}

/// Port of `lastCacheableToolIndex` (`open-sse/translator/formats/claude.js:21`).
pub fn last_cacheable_tool_index(tools: Value) -> Result<Value, String> {
    let Some(tools) = tools.as_array() else {
        return Ok(json!(-1));
    };
    for i in (0..tools.len()).rev() {
        if prop(&tools[i], "defer_loading").and_then(Value::as_bool) != Some(true) {
            return Ok(json!(i));
        }
    }
    Ok(json!(-1))
}

fn contentful_block(block: &Value) -> bool {
    let Some(kind) = block_type(block) else {
        return false;
    };
    match kind {
        "text" => text_nonempty(block),
        "tool_use" | "tool_result" | "image" | "document" | "container_upload" => true,
        _ => false,
    }
}

/// Port of `hasValidContent` (`open-sse/translator/formats/claude.js:49`).
pub fn has_valid_content(msg: Value) -> Result<Value, String> {
    if msg.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'content')".into());
    }
    let Some(content) = prop(&msg, "content") else {
        return Ok(Value::Bool(false));
    };
    let valid = match content {
        Value::String(s) => !s.trim().is_empty(),
        Value::Object(_) => contentful_block(content),
        Value::Array(items) => items.iter().any(contentful_block),
        _ => false,
    };
    Ok(Value::Bool(valid))
}

fn text_block(content: Value) -> Value {
    json!({"type":"text", "text":content})
}
fn role_value(v: &Value) -> Value {
    prop(v, "role").cloned().unwrap_or_else(undefined)
}
fn as_content(v: &Value) -> Vec<Value> {
    v.as_array()
        .cloned()
        .unwrap_or_else(|| vec![text_block(v.clone())])
}

/// Port of `fixToolUseOrdering` (`open-sse/translator/formats/claude.js:117`).
pub fn fix_tool_use_ordering(messages: Value) -> Result<Value, String> {
    if let Some(text) = messages.as_str()
        && text.chars().count() <= 1
    {
        return Ok(messages);
    }
    let Some(messages) = messages.as_array() else {
        if messages.is_null() {
            return Err("TypeError: Cannot read properties of null (reading 'length')".into());
        }
        return Err("TypeError: messages is not iterable".into());
    };
    if messages.len() <= 1 {
        return Ok(Value::Array(messages.clone()));
    }
    let mut fixed = Vec::with_capacity(messages.len());
    for message in messages {
        let mut message = message.clone();
        if !message.is_object() {
            message = json!({"role": undefined(), "content": undefined()});
        }
        if role(&message) == Some("assistant")
            && let Some(content) = prop(&message, "content").and_then(Value::as_array)
            && content.iter().any(|b| block_type(b) == Some("tool_use"))
        {
            let mut found = false;
            let kept: Vec<Value> = content
                .iter()
                .filter(|b| {
                    let kind = block_type(b);
                    if kind == Some("tool_use") {
                        found = true;
                        return true;
                    }
                    if kind == Some("thinking") || kind == Some("redacted_thinking") {
                        return true;
                    }
                    !found
                })
                .cloned()
                .collect();
            if let Some(obj) = message.as_object_mut() {
                obj.insert("content".into(), Value::Array(kept));
            }
        }
        // `last && last.role === msg.role`: only an existing merged turn of the same role.
        let same = fixed
            .last()
            .is_some_and(|last: &Value| role_value(last) == role_value(&message));
        if same && let Some(last) = fixed.last_mut() {
            let previous = as_content(prop(last, "content").unwrap_or(&undefined()));
            let incoming = as_content(prop(&message, "content").unwrap_or(&undefined()));
            let is_result = |b: &&Value| block_type(b) == Some("tool_result");
            let mut merged: Vec<Value> = previous.iter().filter(is_result).cloned().collect();
            merged.extend(incoming.iter().filter(is_result).cloned());
            merged.extend(previous.iter().filter(|b| !is_result(b)).cloned());
            merged.extend(incoming.iter().filter(|b| !is_result(b)).cloned());
            set_prop(last, "content", Value::Array(merged));
        } else {
            let content = as_content(prop(&message, "content").unwrap_or(&undefined()));
            fixed.push(json!({"role": role_value(&message), "content": content}));
        }
    }
    Ok(Value::Array(fixed))
}

/// Port of `shouldUseMidConversationSystem` (`open-sse/translator/formats/claude.js:267`).
pub fn should_use_mid_conversation_system(body: Value, model: Value) -> Result<Value, String> {
    let has_system = match prop(&body, "system") {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    };
    let tools = prop(&body, "tools")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let messages = prop(&body, "messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let first = messages.iter().position(|m| role(m) == Some("system"));
    let has_user_before =
        first.is_some_and(|i| i > 0 && messages[..i].iter().any(|m| role(m) == Some("user")));
    let model = model.as_str().unwrap_or("");
    let model_ok = ["opus", "fable", "sonnet-5-5", "haiku-5-5"]
        .iter()
        .any(|x| model.starts_with(&format!("claude-{x}")));
    Ok(Value::Bool(
        has_system && tools && has_user_before && model_ok,
    ))
}

/// Port of `normalizeClaudePassthrough` (`open-sse/translator/formats/claude.js:280`).
fn delete_prop(value: &mut Value, key: &str) {
    if let Some(object) = value.as_object_mut() {
        object.shift_remove(key);
    }
}
fn set_prop(value: &mut Value, key: &str, item: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert(key.to_owned(), item);
    }
}
fn cache5() -> Value {
    json!({"type":"ephemeral"})
}
fn cache1() -> Value {
    json!({"type":"ephemeral","ttl":"1h"})
}
fn normalize_content(msg: &mut Value) {
    let content = prop(msg, "content").cloned().unwrap_or(Value::Null);
    if content.is_object() && !content.is_null() {
        let mut content = content;
        delete_prop(&mut content, "cache_control");
        set_prop(msg, "content", json!([content]));
    }
}
fn cache_count(body: &Value) -> usize {
    let mut count = 0;
    for key in ["system", "tools"] {
        if let Some(items) = prop(body, key).and_then(Value::as_array) {
            count += items
                .iter()
                .filter(|v| prop(v, "cache_control").is_some_and(nr_js_truthy))
                .count();
        }
    }
    if let Some(messages) = prop(body, "messages").and_then(Value::as_array) {
        for msg in messages {
            if let Some(items) = prop(msg, "content").and_then(Value::as_array) {
                count += items
                    .iter()
                    .filter(|v| prop(v, "cache_control").is_some_and(nr_js_truthy))
                    .count();
            }
        }
    }
    count
}
fn last_cacheable_tool(tools: &[Value]) -> Option<usize> {
    (0..tools.len())
        .rev()
        .find(|i| prop(&tools[*i], "defer_loading").and_then(Value::as_bool) != Some(true))
}
fn mark_last(msg: &mut Value) -> bool {
    let Some(items) = msg.get_mut("content").and_then(Value::as_array_mut) else {
        return false;
    };
    for item in items.iter_mut().rev() {
        if item.is_object()
            && !matches!(
                block_type(item),
                Some("thinking") | Some("redacted_thinking")
            )
        {
            set_prop(item, "cache_control", cache5());
            return true;
        }
    }
    false
}
fn model_string(value: &Value) -> String {
    value.as_str().unwrap_or("").to_owned()
}
fn nr_js_truthy(value: &Value) -> bool {
    nr_jsw::truthy(value)
}
fn nr_js_to_number(value: &Value) -> f64 {
    nr_jsw::to_number(value)
}
fn foreign_server_tool_use(block: &Value) -> bool {
    if block_type(block) != Some("server_tool_use") {
        return false;
    }
    let Some(id) = str_prop(block, "id") else {
        return true;
    };
    let valid = id.strip_prefix("srvtoolu_").is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    });
    !valid
}

/// Port of `isAdaptiveThinkingUnsupported` (claude.js:176): the source regex
/// `haiku[-._]?(\d+)|(?<![\d.])(\d+)(?:[-._]\d+)?[-._]?haiku` (case-insensitive) is scanned
/// leftmost-first by hand because the `regex` crate has no lookbehind.
fn adaptive_unsupported(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    if !lower.contains("haiku") {
        return false;
    }
    let after = regex::Regex::new(r"^haiku[-._]?(\d+)").ok();
    let before = regex::Regex::new(r"^(\d+)(?:[-._]\d+)?[-._]?haiku").ok();
    let bytes = lower.as_bytes();
    for p in 0..bytes.len() {
        // An ASCII byte is always a char boundary, so `lower[p..]` is safe in both arms.
        let caught = if bytes[p] == b'h' {
            after.as_ref().and_then(|re| re.captures(&lower[p..]))
        } else if bytes[p].is_ascii_digit()
            && (p == 0 || !(bytes[p - 1].is_ascii_digit() || bytes[p - 1] == b'.'))
        {
            before.as_ref().and_then(|re| re.captures(&lower[p..]))
        } else {
            None
        };
        if let Some(c) = caught {
            return c
                .get(1)
                .and_then(|m| m.as_str().parse::<f64>().ok())
                .is_some_and(|n| n < 5.0);
        }
    }
    true
}
fn keep_signature(signature: &Value, provider: &Value, model: &Value) -> Result<bool, String> {
    let known = nr_xlate_shared::services_claude_thinking_store::is_known_claude_signature(
        json!({"signature":signature,"provider":provider,"model":model}),
    )?;
    if known == Value::Bool(true) {
        return Ok(true);
    }
    Ok(
        nr_xlate_shared::utils_claude_signature::is_valid_claude_signature(signature.clone())?
            == Value::Bool(true),
    )
}

pub fn normalize_claude_passthrough(
    body: &mut Value,
    model: Value,
    provider: Value,
) -> Result<Value, String> {
    let keep_system = provider.as_str() == Some("claude")
        && should_use_mid_conversation_system(body.clone(), model.clone())? == Value::Bool(true);
    if !body.is_object() {
        return Ok(body.clone());
    }
    let model_text = model_string(&model);
    if prop(body, "thinking")
        .and_then(|v| prop(v, "type"))
        .and_then(Value::as_str)
        == Some("adaptive")
        && adaptive_unsupported(&model_text)
    {
        set_prop(
            body,
            "thinking",
            json!({"type":"enabled","budget_tokens":10000}),
        );
    }
    if adaptive_unsupported(&model_text)
        && prop(body, "output_config")
            .and_then(|v| prop(v, "effort"))
            .is_some()
        && let Some(v) = body.get_mut("output_config")
    {
        delete_prop(v, "effort");
        if v.as_object().is_some_and(|o| o.is_empty()) {
            delete_prop(body, "output_config");
        }
    }
    let original = prop(body, "messages")
        .and_then(Value::as_array)
        .and_then(|a| a.last())
        .and_then(role)
        .map(str::to_owned);
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages {
            normalize_content(msg);
        }
    }
    if !keep_system && let Some(old) = body.get("messages").and_then(Value::as_array).cloned() {
        let mut out = Vec::new();
        for msg in old {
            if role(&msg) != Some("system") {
                out.push(msg);
                continue;
            }
            let text = match prop(&msg, "content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|b| b.as_str().or_else(|| str_prop(b, "text")).unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            if text.trim().is_empty() {
                continue;
            }
            let block = json!({"type":"text","text":text});
            if out.last().and_then(role) == Some("user") {
                if let Some(last) = out.last_mut() {
                    let content = prop(last, "content").cloned().unwrap_or(Value::Null);
                    let mut content = as_content(&content);
                    content.push(block);
                    set_prop(last, "content", Value::Array(content));
                }
            } else {
                out.push(json!({"role":"user","content":[block]}));
            }
        }
        set_prop(body, "messages", Value::Array(out));
    }
    let thinking_enabled = prop(body, "thinking")
        .and_then(|v| prop(v, "type"))
        .and_then(Value::as_str)
        == Some("enabled");
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        let mut dropped_ids = std::collections::HashSet::new();
        for msg in messages.iter_mut() {
            if role(msg) != Some("assistant") {
                continue;
            }
            let mut kept = Vec::new();
            let mut tool = false;
            let mut thinking = false;
            for block in as_content(prop(msg, "content").unwrap_or(&Value::Null)) {
                if foreign_server_tool_use(&block) {
                    if let Some(id) = str_prop(&block, "id") {
                        dropped_ids.insert(id.to_owned());
                    }
                    continue;
                }
                if matches!(
                    block_type(&block),
                    Some("thinking") | Some("redacted_thinking")
                ) {
                    if !text_nonempty(
                        &json!({"text": prop(&block, "thinking").cloned().unwrap_or(Value::Null)}),
                    ) {
                        continue;
                    }
                    if keep_signature(
                        prop(&block, "signature").unwrap_or(&undefined()),
                        &provider,
                        &model,
                    )? {
                        thinking = true;
                        kept.push(block);
                    }
                } else {
                    if block_type(&block) == Some("tool_use") {
                        tool = true;
                    }
                    kept.push(block);
                }
            }
            if thinking_enabled && tool && !thinking {
                let signature = nr_xlate_consts::config::DEFAULT_THINKING_CLAUDE_SIGNATURE;
                kept.insert(
                    0,
                    json!({"type":"thinking","thinking":".","signature":signature}),
                );
            }
            set_prop(msg, "content", Value::Array(kept));
        }
        if !dropped_ids.is_empty() {
            for msg in messages.iter_mut() {
                if let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) {
                    content.retain(|b| {
                        !matches!(
                            block_type(b),
                            Some("tool_result") | Some("web_search_tool_result")
                        ) || !dropped_ids.contains(str_prop(b, "tool_use_id").unwrap_or(""))
                    });
                }
            }
        }
        let filtered: Vec<Value> = messages
            .iter_mut()
            .filter_map(|msg| {
                if let Some(c) = msg.get_mut("content").and_then(Value::as_array_mut) {
                    c.retain(|b| {
                        !(block_type(b) == Some("text") && !text_nonempty(b))
                            && !(matches!(
                                block_type(b),
                                Some("thinking") | Some("redacted_thinking")
                            ) && !str_prop(b, "thinking")
                                .is_some_and(|s| !s.trim().is_empty()))
                    });
                }
                let keep = match msg.get("content") {
                    Some(Value::String(text)) => !text.trim().is_empty(),
                    Some(Value::Array(items)) => !items.is_empty(),
                    _ => true,
                };
                keep.then(|| msg.clone())
            })
            .collect();
        *messages = filtered;
        let result = ensure_trailing_user_turn(
            Value::Array(messages.clone()),
            original.map_or_else(undefined, Value::String),
        )?;
        *messages = result.as_array().cloned().unwrap_or_default();
    }
    Ok(body.clone())
}

/// Port of `ensureTrailingUserTurn` (`open-sse/translator/formats/claude.js:419`).
pub fn ensure_trailing_user_turn(
    messages: Value,
    original_last_role: Value,
) -> Result<Value, String> {
    let Some(items) = messages.as_array() else {
        return Ok(messages);
    };
    if original_last_role.as_str() == Some("assistant")
        || items.last().and_then(role) != Some("assistant")
    {
        return Ok(messages);
    }
    let mut result = items.clone();
    result.push(json!({"role":"user", "content":[{"type":"text", "text":"Continue."}]}));
    Ok(Value::Array(result))
}

/// Port of `anchorClaudeCache` (`open-sse/translator/formats/claude.js:459`).
pub fn anchor_claude_cache(body: &mut Value) -> Result<Value, String> {
    if !body.is_object() {
        return Ok(body.clone());
    }
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages {
            normalize_content(msg);
        }
    }
    if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
        for tool in tools.iter_mut() {
            if prop(tool, "defer_loading").and_then(Value::as_bool) == Some(true) {
                delete_prop(tool, "cache_control");
            }
        }
        let last = last_cacheable_tool(tools);
        for (i, tool) in tools.iter_mut().enumerate() {
            delete_prop(tool, "cache_control");
            if Some(i) == last {
                set_prop(tool, "cache_control", cache1());
            }
        }
    }
    if let Some(system) = body.get_mut("system").and_then(Value::as_array_mut) {
        let last = system.len().checked_sub(1);
        for (i, block) in system.iter_mut().enumerate() {
            if block.is_object() {
                delete_prop(block, "cache_control");
                if Some(i) == last {
                    set_prop(block, "cache_control", cache1());
                }
            }
        }
    }
    if cache_count(body) >= 4 {
        let mut excess = cache_count(body) - 4;
        if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
            for msg in messages.iter_mut() {
                if excess == 0 {
                    break;
                }
                if let Some(items) = msg.get_mut("content").and_then(Value::as_array_mut) {
                    for item in items.iter_mut() {
                        if excess > 0 && prop(item, "cache_control").is_some() {
                            delete_prop(item, "cache_control");
                            excess -= 1;
                        }
                    }
                }
            }
        }
        return Ok(body.clone());
    }
    let budget_available = cache_count(body) < 4;
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages.iter_mut() {
            if let Some(items) = msg.get_mut("content").and_then(Value::as_array_mut) {
                for item in items {
                    delete_prop(item, "cache_control");
                }
            }
        }
        for msg in messages.iter_mut().rev() {
            if role(msg) == Some("assistant") && mark_last(msg) {
                break;
            }
        }
        if !messages.iter().any(|m| {
            role(m) == Some("assistant")
                && prop(m, "content")
                    .and_then(Value::as_array)
                    .is_some_and(|a| a.iter().any(|b| prop(b, "cache_control").is_some()))
        }) {
            for msg in messages.iter_mut().rev() {
                if mark_last(msg) {
                    break;
                }
            }
        }
        let final_tool_results = messages.last().and_then(role) == Some("user")
            && messages
                .last()
                .and_then(|m| prop(m, "content"))
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|b| block_type(b) == Some("tool_result")));
        if final_tool_results
            && budget_available
            && let Some(last) = messages.last_mut()
        {
            mark_last(last);
        }
    }
    Ok(body.clone())
}

/// Port of `hoistToolResultImages` (`open-sse/translator/formats/claude.js:537`).
pub fn hoist_tool_result_images(mut body: Value) -> Result<Value, String> {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(body);
    };
    for msg in messages.iter_mut() {
        if role(msg) != Some("user") {
            continue;
        }
        let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut hoisted = Vec::new();
        for block in content.iter_mut() {
            if block_type(block) != Some("tool_result") {
                continue;
            }
            let Some(items) = block.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };
            let images: Vec<Value> = items
                .iter()
                .filter(|v| block_type(v) == Some("image"))
                .cloned()
                .collect();
            if images.is_empty() {
                continue;
            }
            items.retain(|v| block_type(v) != Some("image"));
            if items.is_empty() {
                *items = vec![json!({"type":"text","text":"(image attached below)"})];
            }
            let id = str_prop(block, "tool_use_id").unwrap_or("");
            hoisted.push(json!({"type":"text","text":format!("[Image from tool result {id}]")}));
            hoisted.extend(images);
        }
        content.extend(hoisted);
    }
    Ok(body)
}

/// Port of `prepareClaudeRequest` (`open-sse/translator/formats/claude.js:559`).
pub fn prepare_claude_request(
    body: &mut Value,
    provider: Value,
    api_key: Value,
    connection_id: Value,
    raw_headers: Value,
    session_id: Value,
) -> Result<Value, String> {
    if body.is_null() || is_undefined(body) {
        return Err("TypeError: Cannot convert undefined or null to object".into());
    }
    let provider_text = provider.as_str().map(str::to_owned);
    let starts_anthropic = provider_text
        .as_deref()
        .is_some_and(|s| s.starts_with("anthropic-compatible-"));
    let is_anthropic = provider_text.as_deref() == Some("claude") || starts_anthropic;
    let registry = provider_text
        .as_deref()
        .map(nr_xlate_shared::providers_registry::provider)
        .unwrap_or(Value::Null);
    let drop_output = registry
        .get("quirks")
        .and_then(|v| v.get("dropOutputConfig"))
        .and_then(Value::as_bool)
        == Some(true);
    // formats/claude.js:560-562 (7bf4dac6): older MiniMax models reject output_config, while
    // M4 accepts output_config.effort — strict `!==` on the model string.
    if drop_output && body.get("model").and_then(Value::as_str) != Some("MiniMax-M4") {
        delete_prop(body, "output_config");
    }
    if !is_anthropic {
        delete_prop(body, "context_management");
    }
    let model_caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
        provider.clone(),
        prop(body, "model").cloned().unwrap_or(Value::Null),
        None,
    )?;
    if model_caps
        .get("thinkingOffType")
        .and_then(Value::as_str)
        .is_some()
        && prop(body, "thinking")
            .and_then(|v| prop(v, "type"))
            .and_then(Value::as_str)
            == Some("disabled")
    {
        let off = model_caps
            .get("thinkingOffType")
            .cloned()
            .unwrap_or(Value::Null);
        set_prop(body, "thinking", json!({"type": off}));
        if let Some(effort) = body
            .get("output_config")
            .and_then(|v| v.get("effort"))
            .and_then(Value::as_str)
            && (effort == "xhigh" || effort == "max")
            && let Some(out) = body.get_mut("output_config")
        {
            set_prop(out, "effort", json!("high"));
        }
    }
    if model_caps.get("forcedToolChoice").and_then(Value::as_bool) == Some(false)
        && matches!(
            prop(body, "tool_choice")
                .and_then(|v| prop(v, "type"))
                .and_then(Value::as_str),
            Some("any") | Some("tool")
        )
    {
        let old = prop(body, "tool_choice").cloned().unwrap_or(Value::Null);
        let mut choice = json!({"type":"auto"});
        if let Some(v) = old.get("disable_parallel_tool_use") {
            set_prop(&mut choice, "disable_parallel_tool_use", v.clone());
        }
        set_prop(body, "tool_choice", choice);
    }
    if body.get("max_tokens").is_some_and(nr_js_truthy) {
        let ceiling = model_caps
            .get("maxOutput")
            .and_then(Value::as_f64)
            .unwrap_or(nr_xlate_consts::config::DEFAULT_MAX_TOKENS as f64);
        let current = nr_js_to_number(body.get("max_tokens").unwrap_or(&Value::Null));
        if current > ceiling {
            set_prop(body, "max_tokens", json!(ceiling));
        }
        let budget = prop(body, "thinking")
            .and_then(|v| prop(v, "budget_tokens"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let now = body
            .get("max_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(current);
        if prop(body, "thinking")
            .and_then(|v| prop(v, "type"))
            .and_then(Value::as_str)
            == Some("enabled")
            && budget > 0.0
            && budget >= now
        {
            let raised = (budget + 1024.0).min(ceiling);
            set_prop(body, "max_tokens", json!(raised));
            if budget >= raised
                && let Some(thinking) = body.get_mut("thinking")
            {
                set_prop(
                    thinking,
                    "budget_tokens",
                    json!((raised - 1024.0).max(1024.0)),
                );
            }
        }
    }
    if let Some(system) = body.get_mut("system").and_then(Value::as_array_mut) {
        let last = system.len().checked_sub(1);
        for (i, block) in system.iter_mut().enumerate() {
            delete_prop(block, "cache_control");
            if Some(i) == last {
                set_prop(block, "cache_control", cache1());
            }
        }
    }
    if !is_anthropic {
        delete_prop(body, "context_management");
    }
    prepare_messages(body, &provider, &connection_id)?;
    prepare_tools(body, &provider);
    // Source line 805: `provider?.startsWith("anthropic-compatible")` is not optional-called.
    let compat = starts_with_compat(&provider)?;
    if provider_text.as_deref() != Some("claude") && !compat {
        *body = hoist_tool_result_images(body.clone())?;
    }
    mark_final_tool_results(body);
    if (provider_text.as_deref() == Some("claude") || compat) && nr_js_truthy(&api_key) {
        let sid = if nr_js_truthy(&session_id) {
            session_id
        } else {
            nr_xlate_shared::utils_session_manager::resolve_session_id(
                json!({"headers":raw_headers,"body":body,"connectionId":connection_id,"scope":"claude"}),
            )?
        };
        *body = nr_xlate_shared::utils_claude_cloaking::apply_cloaking(body.clone(), api_key, sid)?;
    }
    Ok(body.clone())
}

/// `provider?.startsWith("anthropic-compatible")`: nullish is false, a non-string throws.
fn starts_with_compat(provider: &Value) -> Result<bool, String> {
    match provider {
        Value::String(s) => Ok(s.starts_with("anthropic-compatible")),
        Value::Null => Ok(false),
        v if is_undefined(v) => Ok(false),
        _ => Err("TypeError: provider?.startsWith is not a function".into()),
    }
}

fn handles_thinking_blocks(provider: &Value) -> Result<bool, String> {
    if provider.as_str() == Some("claude") {
        return Ok(true);
    }
    Ok(starts_with_compat(provider)? || provider.as_str() == Some("deepseek"))
}

fn thinking_type(body: &Value) -> Option<&str> {
    prop(body, "thinking").and_then(|t| str_prop(t, "type"))
}

fn is_thinking_block(block: &Value) -> bool {
    matches!(
        block_type(block),
        Some("thinking") | Some("redacted_thinking")
    )
}

/// Source lines 625-743: pass 1 (strip markers, drop empty), ordering, pass 2 (reverse).
fn prepare_messages(
    body: &mut Value,
    provider: &Value,
    connection_id: &Value,
) -> Result<(), String> {
    let Some(messages) = body.get("messages").and_then(Value::as_array).cloned() else {
        return Ok(());
    };
    let len = messages.len();
    let original = messages
        .last()
        .and_then(|m| prop(m, "role"))
        .cloned()
        .unwrap_or_else(undefined);
    let mut filtered = Vec::new();
    for (i, mut msg) in messages.into_iter().enumerate() {
        normalize_content(&mut msg);
        if let Some(c) = msg.get_mut("content").and_then(Value::as_array_mut) {
            for b in c {
                delete_prop(b, "cache_control");
            }
        }
        let final_assistant = i + 1 == len && role(&msg) == Some("assistant");
        if final_assistant || has_valid_content(msg.clone())? == Value::Bool(true) {
            filtered.push(msg);
        }
    }
    let ordered = fix_tool_use_ordering(Value::Array(filtered))?;
    let mut filtered = match ensure_trailing_user_turn(ordered, original)? {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    let model = prop(body, "model").cloned().unwrap_or_else(undefined);
    let last_is_user = filtered.last().and_then(role) == Some("user");
    let deep_seek = provider.as_str() == Some("deepseek")
        || (provider.as_str() == Some("opencode-go")
            && nr_xlate_shared::providers_model_helpers::is_deep_seek_model(model.clone())?
                == Value::Bool(true));
    let kind = thinking_type(body).map(str::to_owned);
    let thinking_enabled = last_is_user
        && (kind.as_deref() == Some("enabled")
            || (deep_seek && kind.as_deref() == Some("adaptive")));
    let mut last_done = false;
    for msg in filtered.iter_mut().rev() {
        if role(msg) != Some("assistant") || !prop(msg, "content").is_some_and(Value::is_array) {
            continue;
        }
        if !last_done
            && prop(msg, "content")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        {
            if let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut)
                && let Some(block) = content.iter_mut().rev().find(|b| !is_thinking_block(b))
            {
                set_prop(block, "cache_control", cache5());
            }
            last_done = true;
        }
        if handles_thinking_blocks(provider)? || deep_seek {
            handle_thinking(
                msg,
                body,
                provider,
                connection_id,
                &model,
                deep_seek,
                thinking_enabled,
            )?;
        }
    }
    set_prop(body, "messages", Value::Array(filtered));
    Ok(())
}

/// Source lines 693-739: keep, re-sign or drop thinking blocks; restore or add a placeholder.
fn handle_thinking(
    msg: &mut Value,
    body: &Value,
    provider: &Value,
    connection_id: &Value,
    model: &Value,
    deep_seek: bool,
    thinking_enabled: bool,
) -> Result<(), String> {
    let native = provider.as_str() == Some("claude");
    let mut has_tool_use = false;
    let mut has_kept = false;
    let mut kept = Vec::new();
    let content = prop(msg, "content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for mut block in content {
        if is_thinking_block(&block) {
            let text = match prop(&block, "thinking") {
                None | Some(Value::Null) => String::new(),
                Some(v) if is_undefined(v) => String::new(),
                Some(Value::String(s)) => s.clone(),
                Some(v) => nr_jsw::to_string(v),
            };
            let signature = prop(&block, "signature").cloned().unwrap_or_else(undefined);
            let has_text = !text.trim().is_empty();
            if !has_text && !(native && keep_signature(&signature, provider, model)?) {
                continue;
            }
            if native {
                if keep_signature(&signature, provider, model)? {
                    has_kept = true;
                    kept.push(block);
                }
            } else if deep_seek {
                has_kept = true;
                kept.push(block);
            } else {
                set_prop(
                    &mut block,
                    "signature",
                    json!(nr_xlate_consts::config::DEFAULT_THINKING_CLAUDE_SIGNATURE),
                );
                has_kept = true;
                kept.push(block);
            }
            continue;
        }
        if block_type(&block) == Some("tool_use") {
            has_tool_use = true;
        }
        kept.push(block);
    }
    set_prop(msg, "content", Value::Array(kept));
    if native
        && !has_kept
        && has_tool_use
        && restore_signed_thinking(msg, body, provider, connection_id)?
    {
        has_kept = true;
    }
    if thinking_enabled && !has_kept && has_tool_use {
        let mut block = json!({"type":"thinking","thinking":"."});
        if provider.as_str() != Some("deepseek") && !deep_seek {
            set_prop(
                &mut block,
                "signature",
                json!(nr_xlate_consts::config::DEFAULT_THINKING_CLAUDE_SIGNATURE),
            );
        }
        if let Some(c) = msg.get_mut("content").and_then(Value::as_array_mut) {
            c.insert(0, block);
        }
    }
    Ok(())
}

/// Source lines 205-221.
fn restore_signed_thinking(
    msg: &mut Value,
    body: &Value,
    provider: &Value,
    connection_id: &Value,
) -> Result<bool, String> {
    if !matches!(thinking_type(body), Some("enabled") | Some("adaptive")) {
        return Ok(false);
    }
    let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    let ids: Vec<Value> = content
        .iter()
        .filter(|b| block_type(b) == Some("tool_use"))
        .map(|b| prop(b, "id").cloned().unwrap_or_else(undefined))
        .collect();
    let model = prop(body, "model").cloned().unwrap_or_else(undefined);
    let segments = nr_xlate_shared::services_claude_thinking_store::restore_claude_thinking(
        json!({"toolUseIds":ids,"provider":provider,"model":model,"connectionId":connection_id}),
    )?;
    let Some(segments) = segments.as_array() else {
        return Ok(false);
    };
    let mut restored = false;
    let mut cursor = 0usize;
    for seg in segments {
        let id = prop(seg, "toolUseId");
        let blocks = prop(seg, "blocks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let owner = content.iter().enumerate().position(|(i, b)| {
            i >= cursor && block_type(b) == Some("tool_use") && prop(b, "id") == id
        });
        let Some(owner) = owner else { continue };
        let n = blocks.len();
        let at = cursor.min(content.len());
        content.splice(at..at, blocks);
        cursor = owner + n + 1;
        restored = restored || n > 0;
    }
    Ok(restored)
}

/// Source lines 746-799.
fn prepare_tools(body: &mut Value, provider: &Value) {
    let Some(mut tools) = body.get("tools").and_then(Value::as_array).cloned() else {
        return;
    };
    if provider.as_str() != Some("claude") {
        let registry = provider
            .as_str()
            .map(nr_xlate_shared::providers_registry::provider)
            .unwrap_or(Value::Null);
        let whitelist = registry
            .get("quirks")
            .and_then(|q| q.get("claudeSupportedToolTypes"))
            .and_then(Value::as_array)
            .cloned();
        tools.retain(|tool| match prop(tool, "type") {
            None | Some(Value::Null) => true,
            Some(t) if is_undefined(t) || !nr_js_truthy(t) || t.as_str() == Some("function") => {
                true
            }
            Some(t) => whitelist.as_ref().is_some_and(|w| w.contains(t)),
        });
        for tool in tools.iter_mut() {
            if let Some(f) = prop(tool, "function").filter(|f| nr_js_truthy(f)).cloned() {
                let mut out = serde_json::Map::new();
                for (to, from) in [
                    ("name", "name"),
                    ("description", "description"),
                    ("input_schema", "parameters"),
                ] {
                    if let Some(v) = prop(&f, from).filter(|v| !is_undefined(v)) {
                        out.insert(to.to_owned(), v.clone());
                    }
                }
                *tool = Value::Object(out);
            } else if whitelist.is_none() {
                delete_prop(tool, "type");
            }
        }
    }
    let last = last_cacheable_tool(&tools);
    for (i, tool) in tools.iter_mut().enumerate() {
        delete_prop(tool, "cache_control");
        if Some(i) == last {
            set_prop(tool, "cache_control", cache1());
        }
    }
    if tools.is_empty() {
        delete_prop(body, "tools");
        delete_prop(body, "tool_choice");
    } else {
        set_prop(body, "tools", Value::Array(tools));
    }
}

/// Source lines 444-452.
fn mark_final_tool_results(body: &mut Value) {
    let count = cache_count(body);
    let Some(last) = body
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .and_then(|m| m.last_mut())
    else {
        return;
    };
    let Some(content) = prop(last, "content").and_then(Value::as_array) else {
        return;
    };
    if role(last) != Some("user")
        || !content.iter().any(|b| block_type(b) == Some("tool_result"))
        || content
            .iter()
            .any(|b| prop(b, "cache_control").is_some_and(nr_js_truthy))
        || count >= 4
    {
        return;
    }
    mark_last(last);
}
