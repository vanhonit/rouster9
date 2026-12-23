//! Port of `open-sse/handlers/chatCore/sseToJsonHandler.js:17-389`: the upstream streams, the
//! client wants one JSON answer.
use crate::error_result::create_error_result;
use crate::request_detail::build_request_detail;
use crate::seams::{Callbacks, ChatCoreOutcome, HandlerResponse, Hooks, Logger, UsageStore};
use crate::usage_tracking::canonicalize_usage;
use nr_jsw::props::opt;
use nr_jsw::truthy;
use serde_json::{Value, json};

const CONVERT_FAILED: &str = "Failed to convert streaming response to JSON";

/// The options object of `handleForcedSSEToJson`.
pub struct ForcedSse<'a> {
    /// The executor's response: status, headers, body, chunks.
    pub response: &'a Value,
    pub provider: &'a Value,
    pub model: &'a Value,
    /// The client's format.
    pub source: &'a Value,
    /// The format spoken to the provider.
    pub target: &'a Value,
    pub connection: &'a Value,
    pub api_key: &'a Value,
    pub endpoint: &'a Value,
    pub credentials: &'a Value,
    /// `extractRequestConfig(body, stream)`.
    pub request: Value,
    /// `finalBody || translatedBody || null`.
    pub provider_request: Value,
    pub tool_name_map: &'a Value,
    pub custom_tool_names: &'a Value,
    pub started_at: f64,
}

/// `PROVIDERS[p]?.format === FORMATS.OPENAI_RESPONSES`.
fn is_responses_provider(provider: &Value) -> bool {
    let entry = nr_xlate_shared::providers_registry::provider(provider.as_str().unwrap_or(""));
    opt(&entry, "format") == "openai-responses"
}

fn or(value: Value, fallback: impl FnOnce() -> Value) -> Value {
    if truthy(&value) { value } else { fallback() }
}

/// `value || 0` of a token counter.
fn count(value: &Value) -> i64 {
    value.as_f64().map_or(0, |n| n as i64)
}

impl ForcedSse<'_> {
    /// `handleForcedSSEToJson` (:190-197): whether the answer is read here.
    pub fn handles(&self) -> bool {
        let headers = opt(self.response, "headers");
        let content_type = opt(&headers, "content-type");
        let content_type = content_type.as_str().unwrap_or("");
        content_type.contains("text/event-stream")
            || (content_type.is_empty() && is_responses_provider(self.provider))
    }

    fn chunks(&self) -> Vec<Value> {
        match opt(self.response, "chunks") {
            Value::Array(chunks) if !chunks.is_empty() => chunks,
            _ => vec![opt(self.response, "body")],
        }
    }

    fn succeeded(&self, body: Value) -> Result<Value, String> {
        let body = nr_xlate_shared::utils_opencode_fingerprint::restore_tool_names(
            body,
            self.tool_name_map.clone(),
        )?;
        Ok(ChatCoreOutcome {
            success: true,
            response: HandlerResponse {
                status: 200,
                headers: vec![
                    ("access-control-allow-origin".to_owned(), "*".to_owned()),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ],
                body: json!(nr_jsw::stringify(&body)),
            },
            credentials: self.credentials.clone(),
            stream_formats: None,
            placeholder: None,
        }
        .value())
    }

    /// `appendLog`, `saveUsageStats` and the done line, in the source's order.
    fn save_usage(
        &self,
        tokens: &Value,
        hooks: &mut dyn Hooks,
        usage: &mut dyn UsageStore,
        logger: Option<&mut dyn Logger>,
    ) {
        usage.append_request_log(json!([{
            "model": self.model, "provider": self.provider, "connectionId": self.connection,
            "tokens": tokens, "status": "200 OK"
        }]));
        let first = |keys: [&str; 2]| {
            keys.iter()
                .map(|key| opt(tokens, key))
                .find(|v| !v.is_null() && !nr_jsw::is_undefined(v))
                .map_or(0, |v| count(&v))
        };
        let canonical = canonicalize_usage(tokens);
        if first(["input_tokens", "prompt_tokens"]) != 0
            || first(["output_tokens", "completion_tokens"]) != 0
        {
            usage.save_request_usage(json!([{
                "provider": self.provider, "model": self.model, "tokens": canonical,
                "timestamp": crate::core::iso_ms_for_stream(hooks.now_ms()),
                "connectionId": or(self.connection.clone(), nr_jsw::undefined),
                "apiKey": or(self.api_key.clone(), nr_jsw::undefined),
                "endpoint": or(self.endpoint.clone(), || Value::Null)
            }]));
        }
        if let Some(log) = logger {
            let total = hooks.now_ms() - self.started_at;
            let line = crate::streaming::format_done_line(&canonical, total, 0.0);
            log.line(&log.tag_for_session(""), "📊", &line);
        }
    }

    fn save_detail(
        &self,
        tokens: Value,
        response: Value,
        hooks: &mut dyn Hooks,
        usage: &mut dyn UsageStore,
    ) {
        let total = hooks.now_ms() - self.started_at;
        let timestamp = crate::core::iso_ms_for_stream(hooks.now_ms());
        let detail = build_request_detail(
            json!({
                "provider": self.provider, "model": self.model, "connectionId": self.connection,
                "latency": {"ttft": total, "total": total}, "tokens": tokens,
                "request": self.request, "providerRequest": self.provider_request,
                "providerResponse": Value::Null, "response": response,
                "pxpipe": nr_jsw::undefined(), "status": "success"
            }),
            timestamp,
            self.endpoint.clone(),
            nr_jsw::undefined(),
        );
        usage.save_request_detail(json!([detail]));
    }

    /// `readForcedSSE` (:199-389).
    pub fn read(
        &self,
        hooks: &mut dyn Hooks,
        usage: &mut dyn UsageStore,
        callbacks: &mut dyn Callbacks,
        logger: Option<&mut dyn Logger>,
    ) -> Value {
        let responses = is_responses_provider(self.provider) || self.target == "openai-responses";
        let answer = if responses {
            self.read_responses(hooks, usage, callbacks, logger)
        } else {
            self.read_chat(hooks, usage, callbacks, logger)
        };
        answer.unwrap_or_else(|error| {
            eprintln!("[ChatCore] SSE to JSON failed: {error}");
            create_error_result(502, CONVERT_FAILED, None, None)
        })
    }

    /// The Responses API path (:212-308).
    fn read_responses(
        &self,
        hooks: &mut dyn Hooks,
        usage: &mut dyn UsageStore,
        callbacks: &mut dyn Callbacks,
        logger: Option<&mut dyn Logger>,
    ) -> Result<Value, String> {
        let answer = crate::stream_to_json::convert_responses_stream_to_json(&self.chunks(), hooks);
        callbacks.on_request_success(self.credentials);
        let tokens = opt(&answer, "usage");
        self.save_usage(&tokens, hooks, usage, logger);
        let read = [
            count(&opt(&tokens, "cache_read_input_tokens")),
            count(&opt(&tokens, "cached_tokens")),
        ];
        let read = read.into_iter().find(|n| *n != 0).unwrap_or(0);
        let created = count(&opt(&tokens, "cache_creation_input_tokens"));
        let input = count(&opt(&tokens, "input_tokens")) + read + created;
        let output = count(&opt(&tokens, "output_tokens"));
        let text = pick_assistant_text(&opt(&answer, "output"));
        let status = opt(&answer, "status");
        self.save_detail(
            json!({"prompt_tokens": input, "completion_tokens": output}),
            json!({
                "content": text, "thinking": Value::Null,
                "finish_reason": or(status.clone(), || json!("unknown"))
            }),
            hooks,
            usage,
        );
        if self.source == "openai-responses" {
            return self.succeeded(answer);
        }
        let mut calls = Vec::new();
        for item in opt(&answer, "output").as_array().into_iter().flatten() {
            if opt(item, "type") != "function_call" {
                continue;
            }
            let name = opt(item, "name");
            let id = or(opt(item, "call_id"), || {
                let name = nr_jsw::to_string(&name);
                json!(format!("call_{name}_{}_{}", hooks.now_ms(), calls.len()))
            });
            calls.push(json!({
                "id": id, "type": "function",
                "function": {"name": name, "arguments": arguments_text(&opt(item, "arguments"))}
            }));
        }
        if matches!(
            self.source.as_str(),
            Some("antigravity" | "gemini" | "gemini-cli")
        ) {
            let id = or(opt(&answer, "id"), || {
                json!(format!("resp_{}", hooks.now_ms()))
            });
            return self.succeeded(json!({"response": {
                "candidates": [{
                    "content": {"role": "model", "parts": [{"text": or(text, || json!(""))}]},
                    "finishReason": "STOP", "index": 0
                }],
                "usageMetadata": {
                    "promptTokenCount": input, "candidatesTokenCount": output,
                    "totalTokenCount": input + output
                },
                "modelVersion": self.model, "responseId": id
            }}));
        }
        let has_calls = !calls.is_empty();
        let empty = if has_calls { Value::Null } else { json!("") };
        let mut message = json!({"role": "assistant", "content": or(text, || empty)});
        if has_calls {
            message["tool_calls"] = Value::Array(calls);
        }
        let finish = if has_calls {
            json!("tool_calls")
        } else if status == "completed" || status == "done" {
            json!("stop")
        } else {
            or(status, || json!("stop"))
        };
        let mut client_usage = json!({
            "prompt_tokens": input, "completion_tokens": output, "total_tokens": input + output
        });
        if read > 0 || created > 0 {
            let mut details = json!({});
            if read > 0 {
                details["cached_tokens"] = json!(read);
            }
            if created > 0 {
                details["cache_creation_tokens"] = json!(created);
            }
            client_usage["prompt_tokens_details"] = details;
        }
        let id = or(opt(&answer, "id"), || {
            json!(format!("chatcmpl-{}", hooks.now_ms()))
        });
        let created_at = or(opt(&answer, "created_at"), || {
            json!((hooks.now_ms() / 1000.0).floor() as i64)
        });
        let completion = json!({
            "id": id, "object": "chat.completion", "created": created_at,
            "model": or(opt(&answer, "model"), || self.model.clone()),
            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
            "usage": client_usage
        });
        self.succeeded(self.for_claude(completion)?)
    }

    fn for_claude(&self, completion: Value) -> Result<Value, String> {
        if self.source != "claude" {
            return Ok(completion);
        }
        nr_xlate_shared::concerns_claude_message::open_ai_completion_to_claude_message(completion)
    }

    /// The Chat Completions path (:311-388).
    fn read_chat(
        &self,
        hooks: &mut dyn Hooks,
        usage: &mut dyn UsageStore,
        callbacks: &mut dyn Callbacks,
        logger: Option<&mut dyn Logger>,
    ) -> Result<Value, String> {
        let text: String = self
            .chunks()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .concat();
        let parsed = crate::non_streaming::parse_sse_to_openai_response(&text, self.model, hooks);
        let Some(mut parsed) = parsed else {
            let message = "Invalid SSE response for non-streaming request";
            return Ok(create_error_result(502, message, None, None));
        };
        if let Some(error) = parsed.get("error") {
            let (status, message) = crate::non_streaming::sse_stream_error(error);
            return Ok(create_error_result(status, &message, None, None));
        }
        callbacks.on_request_success(self.credentials);
        let tokens = or(opt(&parsed, "usage"), || json!({}));
        self.save_usage(&tokens, hooks, usage, logger);
        let choice = parsed["choices"][0].clone();
        let message = opt(&choice, "message");
        self.save_detail(
            tokens,
            json!({
                "content": or(opt(&message, "content"), || Value::Null),
                "thinking": or(opt(&message, "reasoning_content"), || Value::Null),
                "finish_reason": or(opt(&choice, "finish_reason"), || json!("unknown"))
            }),
            hooks,
            usage,
        );
        if truthy(&opt(&message, "reasoning_content"))
            && truthy(&opt(&message, "content"))
            && let Some(message) = parsed["choices"][0]["message"].as_object_mut()
        {
            message.remove("reasoning_content");
        }
        if self.source == "openai-responses" {
            let answer = chat_completion_to_responses(
                &parsed,
                self.custom_tool_names,
                json!("completed"),
                &mut || hooks.now_ms(),
            )?;
            return self.succeeded(answer);
        }
        self.succeeded(self.for_claude(parsed)?)
    }
}

/// `typeof v === "string" ? v : JSON.stringify(v || {})`.
fn arguments_text(value: &Value) -> Value {
    if value.is_string() {
        return value.clone();
    }
    json!(nr_jsw::stringify(&or(value.clone(), || json!({}))))
}

/// `textFromResponsesMessageItem` (:17-24).
fn message_text(item: &Value) -> String {
    let content = opt(item, "content");
    let parts = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let typed = parts.iter().find(|c| opt(c, "type") == "output_text");
    typed
        .and_then(|c| opt(c, "text").as_str().map(str::to_owned))
        .or_else(|| {
            parts
                .iter()
                .find_map(|c| opt(c, "text").as_str().map(str::to_owned))
        })
        .unwrap_or_default()
}

/// `pickAssistantMessageForChatCompletion(output).textContent` (:30-40).
fn pick_assistant_text(output: &Value) -> Value {
    let messages: Vec<String> = output
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| opt(item, "type") == "message")
        .map(message_text)
        .collect();
    if messages.is_empty() {
        return Value::Null;
    }
    json!(
        messages
            .iter()
            .rev()
            .find(|t| !t.is_empty())
            .map_or("", |t| t)
    )
}

/// `extractCustomToolInput` (:47-54).
fn custom_tool_input(arguments: &Value) -> Value {
    let text = arguments_text(arguments);
    let input = nr_jsw::parse(text.as_str().unwrap_or("")).map(|parsed| opt(&parsed, "input"));
    input.filter(Value::is_string).unwrap_or(text)
}

/// `chatCompletionToResponses` (:56-110). A JS Set crosses as `{"$set": [...]}`.
/// `openAICompletionToResponses` (nonStreamingHandler.js:33-88) is the same but for `status`.
pub(crate) fn chat_completion_to_responses(
    body: &Value,
    custom: &Value,
    status: Value,
    now_ms: &mut dyn FnMut() -> f64,
) -> Result<Value, String> {
    let message = body["choices"][0]["message"].clone();
    let mut output = Vec::new();
    let reasoning = or(opt(&message, "reasoning_content"), || {
        opt(&message, "reasoning")
    });
    if reasoning.as_str().is_some_and(|text| !text.is_empty()) {
        output.push(json!({
            "type": "reasoning", "summary": [{"type": "summary_text", "text": reasoning}]
        }));
    }
    let text = opt(&message, "content");
    if text.as_str().is_some_and(|text| !text.is_empty()) {
        output.push(json!({
            "type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": text, "annotations": []}]
        }));
    }
    for call in opt(&message, "tool_calls").as_array().into_iter().flatten() {
        let function = opt(call, "function");
        let name = opt(&function, "name");
        // A bug of the original: chatCore.js:230 hands over an array, which has no `has`.
        if custom.is_array() {
            return Err("TypeError: customToolNames?.has is not a function".to_owned());
        }
        let is_custom = custom["$set"]
            .as_array()
            .is_some_and(|names| names.contains(&name));
        let id = or(opt(call, "id"), || json!(""));
        let (kind, prefix) = if is_custom {
            ("custom_tool_call", "ctc")
        } else {
            ("function_call", "fc")
        };
        let mut item = json!({
            "type": kind, "id": format!("{prefix}_{}", nr_jsw::to_string(&id)), "call_id": id,
            "name": or(name, || json!(""))
        });
        let arguments = opt(&function, "arguments");
        if is_custom {
            item["input"] = custom_tool_input(&arguments);
        } else {
            item["arguments"] = arguments_text(&arguments);
        }
        output.push(item);
    }
    let usage = opt(body, "usage");
    let either = |a: &str, b: &str| match count(&opt(&usage, a)) {
        0 => count(&opt(&usage, b)),
        n => n,
    };
    let total = match count(&opt(&usage, "total_tokens")) {
        0 => count(&opt(&usage, "prompt_tokens")) + count(&opt(&usage, "completion_tokens")),
        n => n,
    };
    let id = nr_jsw::to_string(&or(opt(body, "id"), || json!("")));
    let created = or(opt(body, "created"), || {
        json!((now_ms() / 1000.0).floor() as i64)
    });
    Ok(json!({
        "id": format!("resp_{}", id.strip_prefix("chatcmpl-").unwrap_or(&id)),
        "object": "response", "created_at": created,
        "model": or(opt(body, "model"), || json!("unknown")),
        "status": status, "background": false, "error": Value::Null, "output": output,
        "usage": {
            "input_tokens": either("prompt_tokens", "input_tokens"),
            "output_tokens": either("completion_tokens", "output_tokens"),
            "total_tokens": total
        }
    }))
}
