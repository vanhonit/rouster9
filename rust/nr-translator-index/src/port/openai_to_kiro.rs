//! Port of `open-sse/translator/request/openai-to-kiro.js` (OpenAI chat body -> Kiro
//! `conversationState`), private to the hub crate.
//!
//! The bridge refuses the file as a crate of its own (its export logs with `console.error`), so
//! it is proved through the hub: `rust/testkit/xlate-dispatch-diff.mjs --only openai:kiro`
//! replays the original's captured calls. The log line on the invalid-conversation path is a side
//! effect only (ADR-035): the return value is ported, the line is not.

use nr_jsw::{get_undefined, is_undefined, to_string, truthy, undefined};
use nr_xlate_consts::config::KIRO_AGENTIC_SYSTEM_PROMPT;
use nr_xlate_consts::{CLAUDE_BLOCK, DEFAULT_IMAGE_MIME, OPENAI_BLOCK, ROLE};
use nr_xlate_shared::{
    concerns_image, concerns_kiro_conversation, config, utils_kiro_session_replay,
    utils_session_manager,
};
use serde_json::{Map, Value, json};

use super::kiro_common::{
    image_format, is, join, js_trim, length, now_iso, opt, prop, restored_tool_names, strict_eq,
    uuid_v4,
};

/// openai-to-kiro.js:32 `safeJSONParse(str, fallback)`.
fn safe_json_parse(value: &Value, fallback: Value) -> Value {
    let Some(text) = value.as_str() else {
        // `str ?? fallback`
        return if value.is_null() || is_undefined(value) {
            fallback
        } else {
            value.clone()
        };
    };
    serde_json::from_str(text).unwrap_or(fallback)
}

/// The pending buffers of `convertMessages` and its `flushPending` (openai-to-kiro.js:53).
#[derive(Default)]
struct Pending {
    history: Vec<Value>,
    user: Vec<String>,
    assistant: Vec<String>,
    tool_results: Vec<Value>,
    images: Vec<Value>,
    /// `currentRole`: `None` is `null`.
    role: Option<Value>,
}

impl Pending {
    /// openai-to-kiro.js:53-90 `flushPending`.
    fn flush(&mut self) -> Result<(), String> {
        let role = self.role.clone().unwrap_or(Value::Null);
        if is(&role, ROLE::USER) {
            let joined = self.user.join("\n\n");
            let trimmed = js_trim(&joined);
            let content = if trimmed.is_empty() {
                let has_results = Value::Bool(!self.tool_results.is_empty());
                concerns_kiro_conversation::kiro_empty_user_content(has_results)?
            } else {
                json!(trimmed)
            };
            let mut message = Map::new();
            message.insert("content".into(), content);
            message.insert("modelId".into(), json!(""));
            if !self.images.is_empty() {
                message.insert(
                    "images".into(),
                    Value::Array(std::mem::take(&mut self.images)),
                );
            }
            if !self.tool_results.is_empty() {
                let results = Value::Array(std::mem::take(&mut self.tool_results));
                message.insert(
                    "userInputMessageContext".into(),
                    json!({ "toolResults": results }),
                );
            }
            self.history
                .push(json!({ "userInputMessage": Value::Object(message) }));
            self.user.clear();
            self.tool_results.clear();
            self.images.clear();
        } else if is(&role, ROLE::ASSISTANT) {
            let joined = self.assistant.join("\n\n");
            let trimmed = js_trim(&joined);
            let content = if trimmed.is_empty() { "..." } else { trimmed };
            self.history
                .push(json!({ "assistantResponseMessage": { "content": content } }));
            self.assistant.clear();
        }
        Ok(())
    }
}

/// The elements `for (let i = 0; i < messages.length; i++)` visits.
fn elements(messages: &Value) -> Vec<Value> {
    match messages {
        Value::Array(a) => a.clone(),
        Value::String(s) => s.chars().map(|c| json!(c.to_string())).collect(),
        _ => Vec::new(),
    }
}

/// openai-to-kiro.js:108-170: one user (or system / tool) message into the pending buffers.
fn take_user(p: &mut Pending, msg: &Value, was_system: bool) -> Result<(), String> {
    let raw = get_undefined(msg, "content");
    let mut content = String::new();
    if let Some(text) = raw.as_str() {
        content = text.to_owned();
    } else if let Some(blocks) = raw.as_array() {
        let mut text_parts: Vec<Value> = Vec::new();
        for c in blocks {
            let kind = prop(c, "type")?;
            let text = get_undefined(c, "text");
            if is(&kind, OPENAI_BLOCK::TEXT) || truthy(&text) {
                text_parts.push(if truthy(&text) { text } else { json!("") });
            } else if is(&kind, OPENAI_BLOCK::IMAGE_URL) {
                take_image_url(p, c, &mut text_parts)?;
            } else if is(&kind, CLAUDE_BLOCK::IMAGE) {
                let source = opt(c, "source");
                let data = opt(&source, "data");
                if is(&opt(&source, "type"), "base64") && truthy(&data) {
                    let media = get_undefined(&source, "media_type");
                    let media = if truthy(&media) {
                        to_string(&media)
                    } else {
                        DEFAULT_IMAGE_MIME.to_owned()
                    };
                    p.images.push(
                        json!({ "format": image_format(&media), "source": { "bytes": data } }),
                    );
                }
            }
        }
        content = join(&text_parts, "\n");
        for block in blocks
            .iter()
            .filter(|c| is(&get_undefined(c, "type"), CLAUDE_BLOCK::TOOL_RESULT))
        {
            p.tool_results.push(tool_result(block)?);
        }
    }
    if is(&get_undefined(msg, "role"), ROLE::TOOL) {
        let tool_content = raw.as_str().unwrap_or("").to_owned();
        let failed =
            truthy(&get_undefined(msg, "is_error")) || is(&get_undefined(msg, "status"), "error");
        p.tool_results.push(json!({
            "toolUseId": get_undefined(msg, "tool_call_id"),
            "status": if failed { "error" } else { "success" },
            "content": [{ "text": tool_content }],
        }));
    } else if !content.is_empty() {
        p.user.push(if was_system {
            format!("<instructions>\n{content}\n</instructions>")
        } else {
            content
        });
    }
    Ok(())
}

/// openai-to-kiro.js:118-128: an OpenAI `image_url` block (a data URI, else an http(s) URL text).
fn take_image_url(p: &mut Pending, c: &Value, text_parts: &mut Vec<Value>) -> Result<(), String> {
    let url = opt(&opt(c, "image_url"), "url");
    let url = if truthy(&url) { url } else { json!("") };
    let parsed = concerns_image::parse_data_uri(url.clone())?;
    if truthy(&parsed) {
        let mime = to_string(&get_undefined(&parsed, "mimeType"));
        let bytes = get_undefined(&parsed, "base64");
        p.images
            .push(json!({ "format": image_format(&mime), "source": { "bytes": bytes } }));
        return Ok(());
    }
    let Some(url) = url.as_str() else {
        return Err("TypeError: url.startsWith is not a function".into());
    };
    if url.starts_with("http://") || url.starts_with("https://") {
        text_parts.push(json!(format!("[Image: {url}]")));
    }
    Ok(())
}

/// openai-to-kiro.js:143-153: a Claude `tool_result` block inside a user message.
fn tool_result(block: &Value) -> Result<Value, String> {
    let inner = get_undefined(block, "content");
    let text = if let Some(items) = inner.as_array() {
        let mut texts = Vec::new();
        for item in items {
            let t = prop(item, "text")?;
            texts.push(if truthy(&t) { t } else { json!("") });
        }
        join(&texts, "\n")
    } else {
        inner.as_str().unwrap_or("").to_owned()
    };
    let status = if truthy(&get_undefined(block, "is_error")) {
        "error"
    } else {
        "success"
    };
    Ok(json!({
        "toolUseId": get_undefined(block, "tool_use_id"),
        "status": status,
        "content": [{ "text": text }],
    }))
}

/// openai-to-kiro.js:171-220: one assistant message; tool uses close the turn.
fn take_assistant(p: &mut Pending, msg: &Value) -> Result<(), String> {
    let raw = get_undefined(msg, "content");
    let mut text_content = String::new();
    let mut tool_uses = Value::Array(Vec::new());
    if let Some(blocks) = raw.as_array() {
        let mut texts = Vec::new();
        for c in blocks {
            if is(&prop(c, "type")?, OPENAI_BLOCK::TEXT) {
                texts.push(get_undefined(c, "text"));
            }
        }
        text_content = js_trim(&join(&texts, "\n")).to_owned();
        let uses = blocks
            .iter()
            .filter(|c| is(&get_undefined(c, "type"), CLAUDE_BLOCK::TOOL_USE));
        tool_uses = Value::Array(uses.cloned().collect());
    } else if let Some(text) = raw.as_str() {
        text_content = js_trim(text).to_owned();
    }
    let calls = get_undefined(msg, "tool_calls");
    if truthy(&calls) && length(&calls).is_some_and(|n| n > 0) {
        tool_uses = calls;
    }
    if !text_content.is_empty() {
        p.assistant.push(text_content);
    }
    if length(&tool_uses).is_some_and(|n| n > 0) {
        let Some(list) = tool_uses.as_array() else {
            return Err("TypeError: toolUses.map is not a function".into());
        };
        p.flush()?;
        let last_is_assistant = p
            .history
            .last()
            .is_some_and(|m| truthy(&get_undefined(m, "assistantResponseMessage")));
        if last_is_assistant {
            let mut mapped = Vec::new();
            for tc in list {
                mapped.push(tool_use(tc)?);
            }
            let last = p
                .history
                .last_mut()
                .and_then(|m| m.get_mut("assistantResponseMessage"));
            if let Some(o) = last.and_then(Value::as_object_mut) {
                o.insert("toolUses".into(), Value::Array(mapped));
            }
        }
        p.role = None;
    }
    Ok(())
}

/// openai-to-kiro.js:201-214: one tool call (OpenAI `function` shape or Claude `tool_use`).
fn tool_use(tc: &Value) -> Result<Value, String> {
    let function = prop(tc, "function")?;
    let id = get_undefined(tc, "id");
    let id = if truthy(&id) { id } else { json!(uuid_v4()) };
    if truthy(&function) {
        let arguments = get_undefined(&function, "arguments");
        return Ok(json!({
            "toolUseId": id,
            "name": get_undefined(&function, "name"),
            "input": safe_json_parse(&arguments, json!({})),
        }));
    }
    let input = get_undefined(tc, "input");
    Ok(json!({
        "toolUseId": id,
        "name": get_undefined(tc, "name"),
        "input": if truthy(&input) { input } else { json!({}) },
    }))
}

/// openai-to-kiro.js:43 `convertMessages(messages, model)`: `{ history, currentMessage }`.
fn convert_messages(messages: &Value, model: &Value) -> Result<Value, String> {
    let mut p = Pending::default();
    for msg in elements(messages) {
        let mut role = prop(&msg, "role")?;
        let was_system = is(&role, ROLE::SYSTEM);
        if is(&role, ROLE::SYSTEM) || is(&role, ROLE::TOOL) {
            role = json!(ROLE::USER);
        }
        if p.role
            .as_ref()
            .is_some_and(|current| !strict_eq(&role, current))
        {
            p.flush()?;
        }
        p.role = Some(role.clone());
        if is(&role, ROLE::USER) {
            take_user(&mut p, &msg, was_system)?;
        } else if is(&role, ROLE::ASSISTANT) {
            take_assistant(&mut p, &msg)?;
        }
    }
    if p.role.is_some() {
        p.flush()?;
    }
    finish_history(std::mem::take(&mut p.history), model)
}

/// openai-to-kiro.js:228-290 (claude-to-kiro.js:161-213 is the same): the last user turn becomes
/// `currentMessage`, empty contexts go, a missing `modelId` is filled, user turns are merged.
pub(super) fn finish_history(mut history: Vec<Value>, model: &Value) -> Result<Value, String> {
    let mut current = None;
    if let Some(i) = history
        .iter()
        .rposition(|m| truthy(&get_undefined(m, "userInputMessage")))
    {
        current = Some(history.remove(i));
    }
    for item in history.iter_mut() {
        let Some(user) = item
            .get_mut("userInputMessage")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        if user
            .get("userInputMessageContext")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            user.shift_remove("userInputMessageContext");
        }
        if !user.get("modelId").is_some_and(truthy) {
            user.insert("modelId".into(), model.clone());
        }
    }
    let merged = merge_user_turns(history);
    let current = current
        .unwrap_or_else(|| json!({ "userInputMessage": { "content": "", "modelId": model } }));
    Ok(json!({ "history": merged, "currentMessage": current }))
}

/// openai-to-kiro.js:250-276: consecutive user turns merged, their contexts combined.
fn merge_user_turns(history: Vec<Value>) -> Vec<Value> {
    let is_user = |m: &Value| truthy(&get_undefined(m, "userInputMessage"));
    let mut merged: Vec<Value> = Vec::new();
    for current in history {
        let joins = is_user(&current) && merged.last().is_some_and(is_user);
        let target = merged.last_mut().filter(|_| joins);
        let Some(prev) = target
            .and_then(|m| m.get_mut("userInputMessage"))
            .and_then(Value::as_object_mut)
        else {
            merged.push(current);
            continue;
        };
        let cur = get_undefined(&current, "userInputMessage");
        let text = format!(
            "{}\n\n{}",
            to_string(prev.get("content").unwrap_or(&undefined())),
            to_string(&get_undefined(&cur, "content"))
        );
        prev.insert("content".into(), json!(text));
        let cur_ctx = get_undefined(&cur, "userInputMessageContext");
        if !truthy(&cur_ctx) {
            continue;
        }
        let prev_ctx = prev
            .get("userInputMessageContext")
            .cloned()
            .unwrap_or_else(undefined);
        if !truthy(&prev_ctx) {
            prev.insert("userInputMessageContext".into(), cur_ctx);
            continue;
        }
        let Some(ctx) = prev
            .get_mut("userInputMessageContext")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        for key in ["toolResults", "tools"] {
            let add = get_undefined(&cur_ctx, key);
            if let Some(add) = add.as_array().filter(|a| !a.is_empty()) {
                let mut all = ctx
                    .get(key)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                all.extend(add.iter().cloned());
                ctx.insert(key.into(), Value::Array(all));
            }
        }
    }
    merged
}

/// `x || []`.
fn or_empty(v: Value) -> Value {
    if truthy(&v) { v } else { json!([]) }
}

/// A property that is `undefined` is an omitted argument to the shared helpers.
pub(super) fn some_unless_undefined(v: Value) -> Option<Value> {
    if is_undefined(&v) { None } else { Some(v) }
}

/// openai-to-kiro.js:336-341: the profile ARN (never the shared default for account-bound auth).
pub(super) fn profile_arn(credentials: &Value) -> Result<Value, String> {
    let specific = opt(credentials, "providerSpecificData");
    let auth_method = opt(&specific, "authMethod");
    let account_bound =
        is(&auth_method, "api_key") || is(&auth_method, "idc") || is(&auth_method, "external_idp");
    let stored = opt(&specific, "profileArn");
    if truthy(&stored) {
        return Ok(stored);
    }
    if account_bound {
        return Ok(json!(""));
    }
    config::resolve_default_profile_arn(auth_method)
}

/// openai-to-kiro.js:308 `openaiToKiroRequest(model, body, stream, credentials)`.
pub fn openai_to_kiro_request(
    model: &Value,
    body: &Value,
    stream: &Value,
    credentials: &Value,
) -> Result<Value, String> {
    let _ = stream;
    let messages = or_empty(prop(body, "messages")?);
    let tools = or_empty(get_undefined(body, "tools"));
    let temperature = get_undefined(body, "temperature");
    let top_p = get_undefined(body, "top_p");

    let intent = config::resolve_kiro_model_intent(model.clone())?;
    let upstream = get_undefined(&intent, "upstream");
    let agentic = truthy(&get_undefined(&intent, "agentic"));
    let override_ = get_undefined(&intent, "thinkingOverride");
    let thinking_body = config::apply_kiro_thinking_override(body.clone(), override_)?;
    let raw_headers = opt(credentials, "rawHeaders");
    let budget = config::resolve_kiro_thinking_budget(
        thinking_body.clone(),
        some_unless_undefined(raw_headers.clone()),
        get_undefined(&intent, "model").as_str().map(str::to_owned),
    )?;
    let additional = config::build_kiro_additional_model_request_fields_for_model(
        thinking_body.clone(),
        upstream.clone(),
    )?;
    let native = truthy(&config::uses_kiro_native_gpt_effort(
        thinking_body,
        upstream.clone(),
    )?);

    let normalized = concerns_kiro_conversation::normalize_kiro_tool_specs(tools)?;
    let tool_specs = get_undefined(&normalized, "specs");
    let name_map = get_undefined(&normalized, "nameMap");
    let converted = convert_messages(&messages, &upstream)?;
    let profile_arn = profile_arn(credentials)?;

    let timestamp = now_iso();
    let mut system_parts = Vec::new();
    if budget.is_some() && !native {
        system_parts.push(to_string(&config::build_thinking_system_prefix(budget)?));
    }
    if agentic {
        system_parts.push(KIRO_AGENTIC_SYSTEM_PROMPT.to_owned());
    }
    let system_prompt = system_parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let time_context = format!("[Context: Current time is {timestamp}]");
    let content_prefix = [system_prompt.clone(), time_context.clone()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    let connection_id = opt(credentials, "connectionId");
    let identity = utils_session_manager::resolve_session_identity(json!({
        "headers": raw_headers,
        "body": body,
        "connectionId": connection_id,
        "scope": "kiro",
    }))?;
    let conversation_id = get_undefined(&identity, "sessionId");
    // `continuationId` is unused by the payload; the call still draws what the original draws.
    utils_session_manager::resolve_continuation_id(json!({
        "sessionId": conversation_id,
        "connectionId": connection_id,
        "scope": "kiro",
        "ephemeral": get_undefined(&identity, "ephemeral"),
    }))?;
    let replay = utils_kiro_session_replay::apply_kiro_session_replay(json!({
        "conversationId": conversation_id,
        "connectionId": connection_id,
        "modelId": upstream,
        "systemPrompt": system_prompt,
        "contentPrefix": content_prefix,
        "currentContentPrefix": time_context,
        "history": get_undefined(&converted, "history"),
        "currentMessage": get_undefined(&converted, "currentMessage"),
    }))?;
    let canonical = concerns_kiro_conversation::canonicalize_kiro_conversation(json!({
        "history": get_undefined(&replay, "history"),
        "currentMessage": get_undefined(&replay, "currentMessage"),
        "modelId": upstream,
        "toolSpecs": tool_specs,
        "nameMap": name_map,
    }))?;
    if !truthy(&get_undefined(&canonical, "valid")) {
        // openai-to-kiro.js:393 logs the refusal with console.error (a side effect, not ported).
        return Ok(Value::Null);
    }
    let current = prop(&prop(&canonical, "currentMessage")?, "userInputMessage")?;
    build_payload(Payload {
        current: &current,
        upstream: &upstream,
        conversation_id,
        history: get_undefined(&canonical, "history"),
        profile_arn,
        additional,
        temperature,
        top_p,
        name_map: &name_map,
    })
}

/// The values `openaiToKiroRequest` assembles its payload from.
struct Payload<'a> {
    current: &'a Value,
    upstream: &'a Value,
    conversation_id: Value,
    history: Value,
    profile_arn: Value,
    additional: Value,
    temperature: Value,
    top_p: Value,
    name_map: &'a Value,
}

/// openai-to-kiro.js:398-446.
fn build_payload(p: Payload<'_>) -> Result<Value, String> {
    let content = get_undefined(p.current, "content");
    let mut message = Map::new();
    message.insert(
        "content".into(),
        if truthy(&content) { content } else { json!("") },
    );
    message.insert("modelId".into(), p.upstream.clone());
    message.insert("origin".into(), json!("AI_EDITOR"));
    let images = get_undefined(p.current, "images");
    if length(&images).is_some_and(|n| n > 0) {
        message.insert("images".into(), images);
    }
    let context = get_undefined(p.current, "userInputMessageContext");
    if truthy(&context) {
        message.insert("userInputMessageContext".into(), context);
    }
    let mut payload = json!({
        "conversationState": {
            "chatTriggerType": "MANUAL",
            "conversationId": p.conversation_id,
            "currentMessage": { "userInputMessage": Value::Object(message) },
            "history": p.history,
        },
    });
    let Some(out) = payload.as_object_mut() else {
        return Ok(payload);
    };
    if truthy(&p.profile_arn) {
        out.insert("profileArn".into(), p.profile_arn);
    }
    if truthy(&p.additional) {
        out.insert("additionalModelRequestFields".into(), p.additional);
    }
    // `maxTokens` is the constant 32000, so the inference config is always written.
    let mut inference = Map::new();
    inference.insert("maxTokens".into(), json!(32000));
    if !is_undefined(&p.temperature) {
        inference.insert("temperature".into(), p.temperature);
    }
    if !is_undefined(&p.top_p) {
        inference.insert("topP".into(), p.top_p);
    }
    out.insert("inferenceConfig".into(), Value::Object(inference));
    // `_kiroUpstreamModel` is a non-enumerable property (openai-to-kiro.js:434): it never
    // reaches JSON, so it has no counterpart in the value.
    if let Some(map) = restored_tool_names(p.name_map) {
        out.insert("_toolNameMap".into(), map);
    }
    Ok(payload)
}
