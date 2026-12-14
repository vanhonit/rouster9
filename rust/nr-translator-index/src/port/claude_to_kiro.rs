//! Port of `open-sse/translator/request/claude-to-kiro.js` (the DIRECT `claude:kiro` route:
//! Anthropic Messages body -> Kiro `conversationState`), private to the hub crate.
//!
//! The bridge refuses the file as a crate of its own (its export logs with `console.error`), so
//! it is proved through the hub: `rust/testkit/xlate-dispatch-diff.mjs --only claude:kiro`
//! replays the original's captured calls. The log line on the invalid-conversation path is a side
//! effect only (ADR-035): the return value is ported, the line is not.

use nr_jsw::{get_undefined, is_undefined, stringify, to_string, truthy};
use nr_xlate_consts::config::KIRO_AGENTIC_SYSTEM_PROMPT;
use nr_xlate_consts::{CLAUDE_BLOCK, DEFAULT_IMAGE_MIME, ROLE};
use nr_xlate_shared::{
    concerns_kiro_conversation, config, utils_kiro_session_replay, utils_session_manager,
};
use serde_json::{Map, Value, json};

use super::kiro_common::{
    image_format, is, join, js_trim, now_iso, opt, prop, restored_tool_names, strict_eq,
};
use super::openai_to_kiro::{finish_history, profile_arn, some_unless_undefined};

/// The pending buffers of `convertClaudeMessagesToKiro` and its `flushPending`
/// (claude-to-kiro.js:55-79).
#[derive(Default)]
struct Pending {
    history: Vec<Value>,
    user: Vec<Value>,
    assistant: Vec<String>,
    tool_results: Vec<Value>,
    images: Vec<Value>,
    /// `currentRole`: `None` is `null`.
    role: Option<Value>,
}

impl Pending {
    /// claude-to-kiro.js:55-79 `flushPending`: the user turn carries the model id at once.
    fn flush(&mut self, model: &Value) -> Result<(), String> {
        let role = self.role.clone().unwrap_or(Value::Null);
        if is(&role, ROLE::USER) {
            let joined = join(&self.user, "\n\n");
            let trimmed = js_trim(&joined);
            let content = if trimmed.is_empty() {
                let has_results = Value::Bool(!self.tool_results.is_empty());
                concerns_kiro_conversation::kiro_empty_user_content(has_results)?
            } else {
                json!(trimmed)
            };
            let mut message = Map::new();
            message.insert("content".into(), content);
            message.insert("modelId".into(), model.clone());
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

/// `mediaType.split("/")[1] || mediaType` on `source.media_type || DEFAULT_IMAGE_MIME`.
fn image_of(source: &Value, name: &str) -> Result<Value, String> {
    let media = get_undefined(source, "media_type");
    let media = if truthy(&media) {
        media
    } else {
        json!(DEFAULT_IMAGE_MIME)
    };
    let Some(media) = media.as_str() else {
        return Err(format!("TypeError: {name}.split is not a function"));
    };
    Ok(
        json!({ "format": image_format(media), "source": { "bytes": get_undefined(source, "data") } }),
    )
}

/// claude-to-kiro.js:97-124: a `tool_result` block (text only; its images ride as user images).
fn tool_result(p: &mut Pending, block: &Value) -> Result<Value, String> {
    let inner = get_undefined(block, "content");
    let result_content = if let Some(text) = inner.as_str() {
        text.to_owned()
    } else if let Some(items) = inner.as_array() {
        let mut has_image = false;
        for c in items {
            let source = opt(c, "source");
            if is(&opt(c, "type"), CLAUDE_BLOCK::IMAGE) && is(&opt(&source, "type"), "base64") {
                has_image = true;
                p.images.push(image_of(&source, "imageType")?);
            }
        }
        let mut texts = Vec::new();
        for c in items {
            if is(&prop(c, "type")?, CLAUDE_BLOCK::TEXT) {
                texts.push(get_undefined(c, "text"));
            }
        }
        let joined = join(&texts, "\n");
        if !joined.is_empty() {
            joined
        } else if has_image {
            "(image attached)".to_owned()
        } else {
            stringify(&inner)
        }
    } else if truthy(&inner) {
        stringify(&inner)
    } else {
        String::new()
    };
    let status = if truthy(&get_undefined(block, "is_error")) {
        "error"
    } else {
        "success"
    };
    Ok(json!({
        "toolUseId": get_undefined(block, "tool_use_id"),
        "status": status,
        "content": [{ "text": result_content }],
    }))
}

/// claude-to-kiro.js:86-127: one user message into the pending buffers.
fn take_user(p: &mut Pending, msg: &Value) -> Result<(), String> {
    let content = get_undefined(msg, "content");
    if content.is_string() {
        p.user.push(content);
        return Ok(());
    }
    let Some(blocks) = content.as_array() else {
        return Ok(());
    };
    for block in blocks {
        let kind = prop(block, "type")?;
        let source = opt(block, "source");
        if is(&kind, CLAUDE_BLOCK::TEXT) {
            p.user.push(get_undefined(block, "text"));
        } else if is(&kind, CLAUDE_BLOCK::IMAGE) && is(&opt(&source, "type"), "base64") {
            p.images.push(image_of(&source, "mediaType")?);
        } else if is(&kind, CLAUDE_BLOCK::TOOL_RESULT) {
            let result = tool_result(p, block)?;
            p.tool_results.push(result);
        }
    }
    Ok(())
}

/// claude-to-kiro.js:128-156: one assistant message; tool uses close the turn.
fn take_assistant(p: &mut Pending, msg: &Value, model: &Value) -> Result<(), String> {
    let content = get_undefined(msg, "content");
    let mut text_content = String::new();
    let mut tool_uses = Vec::new();
    if let Some(text) = content.as_str() {
        text_content = text.to_owned();
    } else if let Some(blocks) = content.as_array() {
        for block in blocks {
            let kind = prop(block, "type")?;
            if is(&kind, CLAUDE_BLOCK::TEXT) {
                // `textContent += block.text`: an undefined text appends "undefined".
                text_content.push_str(&to_string(&get_undefined(block, "text")));
            } else if is(&kind, CLAUDE_BLOCK::TOOL_USE) {
                let input = get_undefined(block, "input");
                tool_uses.push(json!({
                    "toolUseId": get_undefined(block, "id"),
                    "name": get_undefined(block, "name"),
                    "input": if truthy(&input) { input } else { json!({}) },
                }));
            }
        }
    }
    if !text_content.is_empty() {
        p.assistant.push(text_content);
    }
    if !tool_uses.is_empty() {
        p.flush(model)?;
        let last = p
            .history
            .last_mut()
            .and_then(|m| m.get_mut("assistantResponseMessage"));
        if let Some(o) = last.filter(|m| truthy(m)).and_then(Value::as_object_mut) {
            o.insert("toolUses".into(), Value::Array(tool_uses));
        }
        p.role = None;
    }
    Ok(())
}

/// claude-to-kiro.js:45 `convertClaudeMessagesToKiro(messages, model)`.
fn convert_claude_messages_to_kiro(messages: &[Value], model: &Value) -> Result<Value, String> {
    let mut p = Pending::default();
    for msg in messages {
        let role = prop(msg, "role")?;
        if p.role
            .as_ref()
            .is_some_and(|current| !strict_eq(&role, current))
        {
            p.flush(model)?;
        }
        p.role = Some(role.clone());
        if is(&role, ROLE::USER) {
            take_user(&mut p, msg)?;
        } else if is(&role, ROLE::ASSISTANT) {
            take_assistant(&mut p, msg, model)?;
        }
    }
    if p.role.is_some() {
        p.flush(model)?;
    }
    finish_history(std::mem::take(&mut p.history), model)
}

/// claude-to-kiro.js:216 `extractClaudeSystemText(system)`.
fn extract_claude_system_text(system: &Value) -> String {
    if !truthy(system) {
        return String::new();
    }
    if let Some(text) = system.as_str() {
        return text.to_owned();
    }
    let Some(items) = system.as_array() else {
        return String::new();
    };
    let parts: Vec<Value> = items
        .iter()
        .map(|s| {
            if s.is_string() {
                return s.clone();
            }
            let text = opt(s, "text");
            if truthy(&text) { text } else { json!("") }
        })
        .filter(truthy)
        .collect();
    join(&parts, "\n")
}

/// claude-to-kiro.js:231 `claudeToKiroRequest(model, body, stream, credentials)`.
pub fn claude_to_kiro_request(
    model: &Value,
    body: &Value,
    stream: &Value,
    credentials: &Value,
) -> Result<Value, String> {
    let _ = stream;
    let messages = prop(body, "messages")?
        .as_array()
        .cloned()
        .unwrap_or_default();
    let tools = get_undefined(body, "tools");
    let tools = if tools.is_array() { tools } else { json!([]) };
    let max_tokens = get_undefined(body, "max_tokens");
    let max_tokens = if truthy(&max_tokens) {
        max_tokens
    } else {
        json!(32000)
    };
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
    let converted = convert_claude_messages_to_kiro(&messages, &upstream)?;
    let profile_arn = profile_arn(credentials)?;

    let timestamp = now_iso();
    let mut system_parts = Vec::new();
    if budget.is_some() && !native {
        system_parts.push(to_string(&config::build_thinking_system_prefix(budget)?));
    }
    if agentic {
        system_parts.push(KIRO_AGENTIC_SYSTEM_PROMPT.to_owned());
    }
    let system_instruction = extract_claude_system_text(&get_undefined(body, "system"));
    if !system_instruction.is_empty() {
        system_parts.push(system_instruction);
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
        // claude-to-kiro.js:311 logs the refusal with console.error (a side effect, not ported).
        return Ok(Value::Null);
    }
    let current = prop(&prop(&canonical, "currentMessage")?, "userInputMessage")?;
    let content = get_undefined(&current, "content");
    let mut message = Map::new();
    message.insert(
        "content".into(),
        if truthy(&content) { content } else { json!("") },
    );
    message.insert("modelId".into(), upstream.clone());
    message.insert("origin".into(), json!("AI_EDITOR"));
    let context = get_undefined(&current, "userInputMessageContext");
    if truthy(&context) {
        message.insert("userInputMessageContext".into(), context);
    }
    let images = get_undefined(&current, "images");
    if truthy(&images) {
        message.insert("images".into(), images);
    }
    let mut payload = json!({
        "conversationState": {
            "chatTriggerType": "MANUAL",
            "conversationId": conversation_id,
            "currentMessage": { "userInputMessage": Value::Object(message) },
            "history": get_undefined(&canonical, "history"),
        },
    });
    let Some(out) = payload.as_object_mut() else {
        return Ok(payload);
    };
    if truthy(&profile_arn) {
        out.insert("profileArn".into(), profile_arn);
    }
    if truthy(&additional) {
        out.insert("additionalModelRequestFields".into(), additional);
    }
    // `maxTokens` is `body.max_tokens || 32000`: always truthy, so the config is always written.
    let mut inference = Map::new();
    inference.insert("maxTokens".into(), max_tokens);
    if !is_undefined(&temperature) {
        inference.insert("temperature".into(), temperature);
    }
    if !is_undefined(&top_p) {
        inference.insert("topP".into(), top_p);
    }
    out.insert("inferenceConfig".into(), Value::Object(inference));
    // `_kiroUpstreamModel` is non-enumerable (claude-to-kiro.js:351): it never reaches JSON.
    if let Some(map) = restored_tool_names(&name_map) {
        out.insert("_toolNameMap".into(), map);
    }
    Ok(payload)
}
