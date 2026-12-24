//! The Rust port of `open-sse/translator/index.js`: the translator hub.
//!
//! `translateRequest` pivots source -> openai -> target (or takes a direct route registered for
//! the exact pair), `translateResponse` pivots back. The registry the JS fills by import side
//! effects is the explicit table in `registry.rs`; `register`/`initTranslators` have no
//! counterpart because the table is fixed at build time.

#![forbid(unsafe_code)]

mod claude_to_kiro;
mod cloud_code;
mod kiro_common;
mod openai_to_kiro;
mod pinned;
mod registry;

use nr_jsw::{get_undefined, is_object, is_undefined, to_string, truthy, undefined};
use nr_xlate_consts::formats::{CLAUDE, KIRO, OPENAI, OPENAI_RESPONSES};
use nr_xlate_shared::{
    concerns_thinking_unified, concerns_tool_call, formats_claude, formats_openai,
    providers_registry, services_provider, utils_claude_cloaking, utils_opencode_fingerprint,
    utils_session_manager, utils_stream_helpers,
};
use serde_json::{Value, json};

/// `a !== b` for values that cross the wire: objects/arrays are fresh per call (never the same
/// reference), and NaN is never equal to itself.
fn strict_ne(a: &Value, b: &Value) -> bool {
    let nan = |v: &Value| v.get("$num").and_then(Value::as_str) == Some("NaN");
    if nan(a) || nan(b) || (is_object(a) && is_object(b)) {
        return true;
    }
    a != b
}

/// `x === "literal"`.
fn is_str(v: &Value, s: &str) -> bool {
    v.as_str() == Some(s)
}

/// V8's message for a property read on null/undefined.
fn read_err(v: &Value, key: &str) -> String {
    let base = if v.is_null() { "null" } else { "undefined" };
    format!("TypeError: Cannot read properties of {base} (reading '{key}')")
}

/// A strict-mode assignment `target[key] = value`: written on an object, a TypeError on a
/// primitive. An array property does not cross the wire, so it is dropped.
fn assign(target: &mut Value, key: &str, value: Value) -> Result<(), String> {
    if is_undefined(target) || target.is_null() {
        let base = if target.is_null() {
            "null"
        } else {
            "undefined"
        };
        return Err(format!(
            "TypeError: Cannot set properties of {base} (setting '{key}')"
        ));
    }
    let kind = match target {
        Value::Object(o) => {
            o.insert(key.to_owned(), value);
            return Ok(());
        }
        Value::Array(_) => return Ok(()),
        Value::String(_) => "string",
        Value::Number(_) => "number",
        _ => "boolean",
    };
    Err(format!(
        "TypeError: Cannot create property '{key}' on {kind} '{}'",
        to_string(target)
    ))
}

/// `PROVIDERS[provider]?.quirks?.<name>`, truthy.
fn quirk(provider: &Value, name: &str) -> bool {
    let entry = providers_registry::provider(&to_string(provider));
    truthy(&get_undefined(&get_undefined(&entry, "quirks"), name))
}

/// `xs.includes(item)` for an array (strict equality) or a string (substring).
fn includes(xs: &Value, item: &str) -> bool {
    match xs {
        Value::Array(a) => a.iter().any(|x| is_str(x, item)),
        Value::String(s) => s.contains(item),
        _ => false,
    }
}

/// `stripContentTypes` (index.js:38).
fn strip_content_types(body: &mut Value, strip_list: &Value) -> Result<(), String> {
    if strip_list.is_null() || is_undefined(strip_list) {
        return Err(read_err(strip_list, "length"));
    }
    let len = match strip_list {
        Value::Array(a) => a.len(),
        Value::String(s) => s.encode_utf16().count(),
        _ => 0,
    };
    if len == 0 {
        return Ok(());
    }
    if body.is_null() || is_undefined(body) {
        return Err(read_err(body, "messages"));
    }
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let strip = |kind: &Value| match kind.as_str() {
        Some("image_url") | Some("image") => includes(strip_list, "image"),
        Some("audio_url") | Some("input_audio") => includes(strip_list, "audio"),
        _ => false,
    };
    for msg in messages.iter_mut() {
        if msg.is_null() || is_undefined(msg) {
            return Err(read_err(msg, "content"));
        }
        let Some(content) = msg.get("content").and_then(Value::as_array) else {
            continue;
        };
        let mut kept = Vec::new();
        for part in content {
            if part.is_null() || is_undefined(part) {
                return Err(read_err(part, "type"));
            }
            if !strip(&get_undefined(part, "type")) {
                kept.push(part.clone());
            }
        }
        let next = if kept.is_empty() {
            json!("")
        } else {
            Value::Array(kept)
        };
        assign(msg, "content", next)?;
    }
    Ok(())
}

/// `detectClientLastRole` (index.js:60).
fn detect_client_last_role(body: &Value) -> Value {
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        return messages
            .last()
            .map_or_else(undefined, |m| get_undefined(m, "role"));
    }
    let items = body
        .get("contents")
        .and_then(Value::as_array)
        .or_else(|| body.get("input").and_then(Value::as_array));
    let Some(items) = items else {
        return undefined();
    };
    let role = items
        .last()
        .map_or_else(undefined, |m| get_undefined(m, "role"));
    if is_str(&role, "assistant") || is_str(&role, "model") {
        json!("assistant")
    } else {
        undefined()
    }
}

/// `reqLogger?.logOpenAIRequest?.(result)`: a function cannot cross the wire, so a present,
/// non-nullish member is not callable.
fn log_openai_request(req_logger: &Value) -> Result<(), String> {
    if req_logger.is_null() || is_undefined(req_logger) {
        return Ok(());
    }
    let member = get_undefined(req_logger, "logOpenAIRequest");
    if member.is_null() || is_undefined(&member) {
        return Ok(());
    }
    Err("TypeError: reqLogger?.logOpenAIRequest is not a function".into())
}

/// `credentials?.accessToken || credentials?.apiKey || null`.
fn api_key_of(credentials: &Value) -> Value {
    for k in ["accessToken", "apiKey"] {
        let v = get_undefined(credentials, k);
        if truthy(&v) {
            return v;
        }
    }
    Value::Null
}

/// A JS default parameter (`= null`) applies to `undefined` only.
fn or_null(v: Option<Value>) -> Value {
    match v {
        Some(v) if !is_undefined(&v) => v,
        _ => Value::Null,
    }
}

/// One registered translator call on the hub's `result`. While `result` is still the caller's
/// `body` object, what the translator does to its input lands on `body`; its return value is a
/// new object from then on.
struct Hop<'a> {
    body: &'a mut Value,
    result: &'a mut Value,
    aliased: &'a mut bool,
}

impl Hop<'_> {
    fn call(
        &mut self,
        k: &str,
        model: &Value,
        stream: &Value,
        creds: &Value,
        opts: Option<Value>,
    ) -> Result<(), String> {
        let out =
            registry::call_request(k, model.clone(), self.result, stream.clone(), creds, opts);
        if *self.aliased {
            *self.body = self.result.clone();
        }
        let out = out?;
        // A translator with nothing to do returns its input object (`return body`): an answer
        // equal to the input is taken as that same object, so later in-place steps still reach
        // the caller's `body`. Object identity does not cross into Rust; equality is the proxy.
        if out != *self.result {
            *self.aliased = false;
        }
        *self.result = out;
        Ok(())
    }
}

/// Port of `translateRequest` (`open-sse/translator/index.js:69`).
#[allow(clippy::too_many_arguments)]
pub fn translate_request(
    source_format: serde_json::Value,
    target_format: serde_json::Value,
    model: serde_json::Value,
    body: &mut serde_json::Value,
    stream: Option<bool>,
    credentials: &mut Option<serde_json::Value>,
    provider: Option<serde_json::Value>,
    req_logger: Option<serde_json::Value>,
    strip_list: Option<serde_json::Value>,
    connection_id: Option<serde_json::Value>,
    client_tool: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    translate_request_tracked(
        source_format,
        target_format,
        model,
        body,
        stream,
        credentials,
        provider,
        req_logger,
        strip_list,
        connection_id,
        client_tool,
    )
    .map(|(result, _)| result)
}

/// `translateRequest` plus whether the answer is still the caller's `body` OBJECT (no pair
/// translator returned a new one). A caller that keeps mutating the answer (chatCore.js:242-347)
/// mutates its own `body` too in that case, which the Rust values cannot share.
#[allow(clippy::too_many_arguments)]
pub fn translate_request_tracked(
    source_format: serde_json::Value,
    target_format: serde_json::Value,
    model: serde_json::Value,
    body: &mut serde_json::Value,
    stream: Option<bool>,
    credentials: &mut Option<serde_json::Value>,
    provider: Option<serde_json::Value>,
    req_logger: Option<serde_json::Value>,
    strip_list: Option<serde_json::Value>,
    connection_id: Option<serde_json::Value>,
    client_tool: Option<serde_json::Value>,
) -> Result<(serde_json::Value, bool), String> {
    let _ = client_tool;
    let stream = Value::Bool(stream.unwrap_or(true));
    let provider = or_null(provider);
    let req_logger = or_null(req_logger);
    // The bindings read a JS `null` as `None` and `undefined` as the marker: only `undefined`
    // takes the default `[]`.
    let strip_list = match strip_list {
        None => Value::Null,
        Some(v) if is_undefined(&v) => json!([]),
        Some(v) => v,
    };
    let connection_id = or_null(connection_id);
    let mut creds = or_null(credentials.clone());

    // JS `result` is the caller's `body` object until a pair translator returns a new one:
    // every in-place step before that point is visible to the caller (`aliased`).
    let mut result = body.clone();
    let mut aliased = true;
    let client_last_role = detect_client_last_role(&result);
    strip_content_types(&mut result, &strip_list)?;
    services_provider::normalize_thinking_config(&mut result)?;
    concerns_tool_call::ensure_tool_call_ids(&mut result)?;
    if !is_str(&target_format, KIRO) {
        concerns_tool_call::fix_missing_tool_responses(&mut result)?;
    }
    let thinking_intent = concerns_thinking_unified::capture_thinking(result.clone())?;
    let scope = target_format.as_str().map(str::to_owned);
    let client_session_id = utils_session_manager::capture_session_id(
        result.clone(),
        creds.clone(),
        connection_id.clone(),
        scope,
    )?;
    if truthy(&creds) {
        assign(&mut creds, "_clientSessionId", client_session_id.clone())?;
        *credentials = Some(creds.clone());
    }
    let caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
        provider.clone(),
        model.clone(),
        Some(undefined()),
    )?;
    let max_output = get_undefined(&caps, "maxOutput");
    let options = json!({
        "preserveCacheControl": is_str(&target_format, OPENAI) && quirk(&provider, "preserveCacheControl"),
        "modelMaxOutput": if truthy(&max_output) { max_output } else { undefined() },
    });

    let mut responses_tools = Value::Null;
    if strict_ne(&source_format, &target_format) {
        let source = to_string(&source_format);
        let target = to_string(&target_format);
        let mut hop = Hop {
            body: &mut *body,
            result: &mut result,
            aliased: &mut aliased,
        };
        let direct = format!("{source}:{target}");
        if registry::has_request(&direct) {
            hop.call(&direct, &model, &stream, &creds, Some(options.clone()))?;
            if !truthy(hop.result) {
                return Ok((Value::Null, false));
            }
        } else {
            let to_openai = format!("{source}:{OPENAI}");
            if !is_str(&source_format, OPENAI) && registry::has_request(&to_openai) {
                hop.call(&to_openai, &model, &stream, &creds, Some(options.clone()))?;
                if !truthy(hop.result) {
                    return Ok((Value::Null, false));
                }
                if is_str(&source_format, OPENAI_RESPONSES) {
                    responses_tools = hop.result.clone();
                }
                log_openai_request(&req_logger)?;
            }
            let from_openai = format!("{OPENAI}:{target}");
            if !is_str(&target_format, OPENAI) && registry::has_request(&from_openai) {
                hop.call(&from_openai, &model, &stream, &creds, None)?;
            }
        }
    }

    let kiro_mapped = is_str(&target_format, KIRO)
        && (is_str(&source_format, OPENAI) || is_str(&source_format, CLAUDE));
    if !kiro_mapped {
        let target = target_format.clone();
        concerns_thinking_unified::apply_thinking(
            target,
            model.clone(),
            &mut result,
            provider.clone(),
            thinking_intent,
        )?;
    }
    if is_str(&target_format, OPENAI) {
        result = formats_openai::filter_to_open_ai_format(&mut result, Some(options))?;
    }
    if is_str(&target_format, CLAUDE) {
        let api_key = api_key_of(&creds);
        let raw_headers = or_null(Some(get_undefined(&creds, "rawHeaders")));
        let session = or_null(Some(client_session_id));
        result = formats_claude::prepare_claude_request(
            &mut result,
            provider.clone(),
            api_key,
            connection_id,
            raw_headers,
            session,
        )?;
        if let Some(messages) = result.get("messages").filter(|m| m.is_array()).cloned() {
            let fixed = formats_claude::ensure_trailing_user_turn(messages, client_last_role)?;
            assign(&mut result, "messages", fixed)?;
        }
    }
    if quirk(&provider, "cloakToolsOnOAuth") {
        let api_key = api_key_of(&creds);
        let oauth = match &api_key {
            Value::Null => false,
            Value::String(s) => s.contains("sk-ant-oat"),
            Value::Array(_) => includes(&api_key, "sk-ant-oat"),
            _ => return Err("TypeError: apiKey?.includes is not a function".into()),
        };
        if oauth {
            let cloaked = utils_claude_cloaking::cloak_claude_tools(result)?;
            let map = get_undefined(&cloaked, "toolNameMap");
            result = get_undefined(&cloaked, "body");
            let size = map
                .get("$map")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if size > 0 {
                assign(&mut result, "_toolNameMap", map)?;
            }
        }
    }
    keep_responses_tools(&mut result, &responses_tools)?;
    if aliased {
        *body = result.clone();
    }
    Ok((result, aliased))
}

/// index.js:186-191: the client's tool metadata goes past the provider's own renames.
fn keep_responses_tools(result: &mut Value, tools: &Value) -> Result<(), String> {
    use nr_xlate_shared::response_openai_responses::{namespaces_key, namespaces_of};
    if !truthy(result) || !truthy(tools) {
        return Ok(());
    }
    let namespaces = namespaces_of(&get_undefined(tools, "_toolNameMap"));
    if truthy(&namespaces) {
        let key = namespaces_key();
        let map = get_undefined(result, "_toolNameMap");
        let mut entries = match map.get("$map") {
            Some(Value::Array(entries)) => entries.clone(),
            _ => Vec::new(),
        };
        match entries.iter_mut().find(|entry| entry[0] == key) {
            Some(entry) => entry[1] = namespaces,
            None => entries.push(json!([key, namespaces])),
        }
        assign(result, "_toolNameMap", json!({ "$map": entries }))?;
    }
    let custom = get_undefined(tools, "_customToolNames");
    if truthy(&custom) {
        assign(result, "_customToolNames", custom)?;
    }
    Ok(())
}

/// `converted ? (Array.isArray(converted) ? converted : [converted]) : []`.
fn spread(converted: Value) -> Vec<Value> {
    match converted {
        Value::Array(a) => a,
        v if truthy(&v) => vec![v],
        _ => Vec::new(),
    }
}

/// Port of `translateResponse` (`open-sse/translator/index.js:184`).
pub fn translate_response(
    target_format: serde_json::Value,
    source_format: serde_json::Value,
    chunk: serde_json::Value,
    state: &mut serde_json::Value,
) -> Result<serde_json::Value, String> {
    let map_of = |state: &Value| get_undefined(state, "toolNameMap");
    if !strict_ne(&source_format, &target_format) {
        let mut chunk = chunk;
        if truthy(state) && truthy(&chunk) && is_object(&chunk) {
            if !truthy(&get_undefined(state, "streamToolCallIds")) {
                assign(state, "streamToolCallIds", json!({"$map": []}))?;
            }
            let mut seen = get_undefined(state, "streamToolCallIds");
            utils_stream_helpers::ensure_stream_tool_call_ids(&mut chunk, &mut seen)?;
            if let Some(o) = state.as_object_mut() {
                o.insert("streamToolCallIds".into(), seen);
            }
        }
        let map = map_of(state);
        let decloaked = utils_claude_cloaking::decloak_stream_chunk(chunk, map.clone())?;
        return Ok(json!([utils_opencode_fingerprint::restore_tool_names(
            decloaked, map
        )?]));
    }

    let target = to_string(&target_format);
    let source = to_string(&source_format);
    let direct = format!("{target}:{source}");
    if registry::has_response(&direct) {
        let converted = registry::call_response(&direct, chunk, state)?;
        return utils_opencode_fingerprint::restore_tool_names(
            Value::Array(spread(converted)),
            map_of(state),
        );
    }

    let mut results = vec![chunk.clone()];
    let to_openai = format!("{target}:{OPENAI}");
    if !is_str(&target_format, OPENAI) && registry::has_response(&to_openai) {
        results = spread(registry::call_response(&to_openai, chunk, state)?);
    }
    let from_openai = format!("{OPENAI}:{source}");
    if !is_str(&source_format, OPENAI) && registry::has_response(&from_openai) {
        let mut finals = Vec::new();
        for r in results {
            finals.extend(spread(registry::call_response(&from_openai, r, state)?));
        }
        results = finals;
    }
    // `results._openaiIntermediate` (index.js:246) is a property on the array itself, for
    // logging only: an array property does not cross the wire, so it has no counterpart here.
    utils_opencode_fingerprint::restore_tool_names(Value::Array(results), map_of(state))
}

/// Port of `needsTranslation` (`open-sse/translator/index.js:254`).
pub fn needs_translation(
    source_format: serde_json::Value,
    target_format: serde_json::Value,
) -> Result<serde_json::Value, String> {
    Ok(Value::Bool(strict_ne(&source_format, &target_format)))
}

/// Port of `initState` (`open-sse/translator/index.js:259`).
pub fn init_state(source_format: serde_json::Value) -> Result<serde_json::Value, String> {
    let mut state = json!({
        "messageId": null,
        "model": null,
        "textBlockStarted": false,
        "thinkingBlockStarted": false,
        "inThinkingBlock": false,
        "currentBlockIndex": null,
        "toolCalls": {"$map": []},
        "streamToolCallIds": {"$map": []},
        "finishReason": null,
        "finishReasonSent": false,
        "usage": null,
        "contentBlockIndex": -1,
    });
    if !is_str(&source_format, OPENAI_RESPONSES) {
        return Ok(state);
    }
    let response_id = format!("resp_{}", nr_jsw::number_to_string(pinned::now_ms()));
    let created = (pinned::now_ms() / 1000.0).floor();
    let extra = json!({
        "seq": 0,
        "responseId": response_id,
        "created": created,
        "started": false,
        "msgTextBuf": {},
        "msgItemAdded": {},
        "msgContentAdded": {},
        "msgItemDone": {},
        "reasoningId": "",
        "reasoningIndex": -1,
        "reasoningBuf": "",
        "reasoningPartAdded": false,
        "reasoningDone": false,
        "inThinking": false,
        "funcArgsBuf": {},
        "funcNames": {},
        "funcCallIds": {},
        "funcItemAdded": {},
        "funcArgsDone": {},
        "funcItemDone": {},
        "customToolNames": {"$set": []},
        "responsesUsage": null,
        "completionPending": false,
        "completedSent": false,
    });
    if let (Some(base), Value::Object(more)) = (state.as_object_mut(), extra) {
        base.extend(more);
    }
    Ok(state)
}
