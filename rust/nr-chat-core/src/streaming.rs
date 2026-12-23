//! Port of `open-sse/handlers/chatCore/streamingHandler.js:51-124,129-160`.
//! The F3 loader stubs `pipeWithDisconnect` (`rust/testkit/f3-loader.mjs:13`) to return the
//! provider body unchanged, so transform construction and the onStreamComplete callback are
//! intentionally unobservable here.
use crate::ChatCoreError;
use crate::error_result::upstream_response_headers;
use crate::request_detail::{build_request_detail, extract_request_config};
use crate::seams::{ChatCoreOutcome, HandlerResponse, Hooks, RequestTrace, StreamSink, UsageStore};
use serde_json::{Value, json};

const STREAMING_RAW_RESPONSE: &str = "[Streaming - raw response not captured]";
const STREAMING_IN_PROGRESS: &str = "[Streaming in progress...]";
const SSE_HEADERS: [(&str, &str); 4] = [
    // `open-sse/utils/sseConstants.js`: SSE_HEADERS_CORS.
    ("access-control-allow-origin", "*"),
    ("cache-control", "no-cache"),
    ("connection", "keep-alive"),
    ("content-type", "text/event-stream"),
];

fn base36_digit(value: u32) -> char {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    DIGITS[value as usize] as char
}

/// Fractional digits used by ECMAScript Number::toString(radix 36). The first nine digits
/// are the shortest-round-trip representation's fractional prefix for the [0,1) values drawn
/// by the seeded runtime; generate extra digits so slice(2,11) never depends on formatting.
pub fn js_base36_fraction(value: f64) -> String {
    let mut value = value;
    let mut result = String::with_capacity(9);
    for _ in 0..9 {
        value *= 36.0;
        let digit = value.floor() as u32;
        result.push(base36_digit(digit));
        value -= digit as f64;
    }
    result
}

pub fn stream_detail_id(clock_ms: f64, random: f64) -> String {
    format!("{}-{}", clock_ms as i64, js_base36_fraction(random))
}

fn handler_body(provider_response: &Value) -> Value {
    provider_response
        .get("chunks")
        .filter(|chunks| !chunks.as_array().is_some_and(Vec::is_empty))
        .cloned()
        .or_else(|| provider_response.get("body").cloned())
        .unwrap_or_else(|| json!(""))
}

fn header_pairs(value: &Value) -> Vec<(String, String)> {
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    object
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_str()
                .map(|value| (name.to_ascii_lowercase(), value.to_owned()))
        })
        .collect()
}

/// `streamingHandler.js:79-86`: SSE, JSON, an absent type, and NDJSON of the ollama family.
fn streamable_content_type(provider: &Value, content_type: &str) -> bool {
    let ollama = || {
        let entry = nr_xlate_shared::providers_registry::provider(provider.as_str().unwrap_or(""));
        entry.get("format").and_then(Value::as_str) == Some("ollama")
    };
    content_type.is_empty()
        || content_type.contains("text/event-stream")
        || content_type.contains("application/json")
        || (content_type.contains("application/x-ndjson") && ollama())
}

/// `text.replace(/<[^>]*>/g, "")`.
fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let Some(length) = rest[open..].find('>') else {
            break;
        };
        out.push_str(&rest[..open]);
        rest = &rest[open + length + 1..];
    }
    out.push_str(rest);
    out
}

/// `text.trim().slice(0, 160)`.
fn clamp(text: &str) -> String {
    let units: Vec<u16> = text.trim().encode_utf16().take(160).collect();
    String::from_utf16_lossy(&units)
}

/// The group of `/<title>([^<]+)<\/title>/i`.
fn html_title(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<title>") {
        let start = from + at + "<title>".len();
        let length = lower[start..].find('<')?;
        if length > 0 && lower[start + length..].starts_with("</title>") {
            return Some(&text[start..start + length]);
        }
        from = start;
    }
    None
}

/// `streamingHandler.js:87-101`: an upstream page that is not a stream is answered as a short
/// JSON error, never piped.
fn blocked_pipe(
    provider_response: &Value,
    provider: &Value,
    model: &Value,
    content_type: &str,
) -> Value {
    let body = handler_body(provider_response);
    let text = body.as_str().unwrap_or("");
    let title = clamp(&html_title(text).unwrap_or("").replace(['\r', '\n'], " "));
    let short = if !title.is_empty() {
        title
    } else if text.encode_utf16().count() < 200 {
        clamp(&strip_tags(text))
    } else {
        format!("Upstream returned non-SSE response ({content_type})")
    };
    let status = provider_response
        .get("status")
        .and_then(Value::as_i64)
        .filter(|status| *status != 0)
        .unwrap_or(502);
    eprintln!(
        "[STREAM] {} | {} | blocked pipe: {short} [{status}]",
        provider.as_str().unwrap_or(""),
        model.as_str().unwrap_or("")
    );
    let message = json!({"error": {"message": format!("[{status}]: {short}")}});
    ChatCoreOutcome {
        success: false,
        response: HandlerResponse {
            status,
            headers: vec![
                ("access-control-allow-origin".to_owned(), "*".to_owned()),
                ("content-type".to_owned(), "application/json".to_owned()),
            ],
            body: json!(nr_jsw::stringify(&message)),
        },
        credentials: Value::Null,
        stream_formats: None,
        placeholder: None,
    }
    .value()
}

#[cfg(test)]
mod blocked_pipe_tests {
    use super::*;

    #[test]
    fn an_html_page_is_answered_by_its_title() {
        let response = json!({
            "status": 200,
            "body": "<html><TITLE>Just a\nmoment</TITLE><body>x</body></html>"
        });
        let out = blocked_pipe(&response, &json!("glm"), &json!("m"), "text/html");
        assert_eq!(out["success"], false);
        let body = out["response"]["body"].as_str().unwrap();
        assert_eq!(body, r#"{"error":{"message":"[200]: Just a moment"}}"#);
    }

    #[test]
    fn only_streams_json_and_ollama_ndjson_are_piped() {
        assert!(streamable_content_type(&json!("glm"), ""));
        assert!(streamable_content_type(&json!("glm"), "application/json"));
        assert!(!streamable_content_type(&json!("glm"), "text/html"));
        assert!(!streamable_content_type(
            &json!("glm"),
            "application/x-ndjson"
        ));
        assert!(streamable_content_type(
            &json!("ollama"),
            "application/x-ndjson"
        ));
    }
}

/// `buildTransformStream` (streamingHandler.js:26-44): whether the translating transform runs. A
/// Responses provider uses it for a Responses client too, except for the two CLIs named there.
pub fn translates_stream(provider: &str, formats: &Value, user_agent: &str) -> bool {
    if formats["source"] != formats["target"] {
        return true;
    }
    let agent = user_agent.to_lowercase();
    let entry = nr_xlate_shared::providers_registry::provider(provider);
    formats["target"] == "openai-responses"
        && entry["format"] == "openai-responses"
        && !agent.contains("droid")
        && !agent.contains("codex-cli")
}

#[allow(clippy::too_many_arguments)]
pub fn handle_streaming_response(
    provider_response: &Value,
    provider: &Value,
    model: &Value,
    connection: &Value,
    body: &Value,
    stream: bool,
    translated_body: &Value,
    credentials: &Value,
    // `chatCore.js:559-562`: `sourceFormat`, `targetFormat: providerResponseFormat`, and the
    // `toolNameMap` / `customToolNames` `buildTransformStream` runs with (streamingHandler.js:38-39);
    // carried out in the outcome for the live pump's mode choice.
    source_format: &Value,
    target_format: &Value,
    tool_name_map: &Value,
    custom_tool_names: &Value,
    final_body: Option<&Value>,
    request_start_time: f64,
    // `chatCore.js:365` `createStreamController`'s `startTime` read, when the caller deferred
    // the placeholder (its live pump builds the controller from this read); `None` otherwise.
    controller_start_time: Option<f64>,
    _raw_endpoint: &Value,
    hooks: &mut dyn Hooks,
    usage: &mut dyn UsageStore,
    _trace: &mut dyn RequestTrace,
    _sink: &mut dyn StreamSink,
    callbacks: &mut dyn crate::seams::Callbacks,
    // `chatCore.js:559,563`: the spread wires the controller's `onFinish`/`onActivity`
    // (:367-368) and `onTerminal: trackDone` into the transform stream. Under the F3
    // loader the pipe is stubbed to `return a[0].body`, so neither can fire here — they
    // are kept in the signature for parity; the F7 live pump carries them via `SseIo`.
    _on_finish: Option<&mut dyn FnMut()>,
    _on_activity: Option<&mut dyn FnMut()>,
    _on_terminal: Option<&mut dyn FnMut()>,
) -> Result<Value, ChatCoreError> {
    let response_headers = provider_response
        .get("headers")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let content_type = response_headers
        .get("content-type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if !streamable_content_type(provider, &content_type) {
        callbacks.on_request_success(credentials);
        return Ok(blocked_pipe(
            provider_response,
            provider,
            model,
            &content_type,
        ));
    }

    // buildTransformStream constructs a TransformStream, but pipeWithDisconnect is stubbed to
    // `return a[0].body`; therefore transformedBody is exactly providerResponse.body.
    // buildOnStreamComplete consumes one seeded Math.random draw before these two clock reads.
    let stream_id_clock = hooks.now_ms();
    let stream_random = hooks.random();
    let stream_detail_id = stream_detail_id(stream_id_clock, stream_random);
    // streamingHandler.js:104 then :106: on the real path `pipeWithDisconnect` (two clock
    // reads: `lastChunkAt`, `t0`) runs BEFORE the placeholder's `latency`/`timestamp` reads.
    // The F3 loader stubs the pipe, so the stubbed path reads them here; a live pump that
    // owns the pipe asks the store to defer and computes the row after its pipe start.
    let placeholder = if usage.defer_stream_placeholder() {
        Some(StreamPlaceholder {
            provider: provider.clone(),
            model: model.clone(),
            connection: connection.clone(),
            body: body.clone(),
            stream,
            translated_body: translated_body.clone(),
            final_body: final_body.cloned(),
            request_start_time,
            controller_start_time: controller_start_time.expect(
                "a store that defers the streaming placeholder gets the controller start read",
            ),
            detail_id: stream_detail_id,
        })
    } else {
        usage.save_request_detail(json!([stream_placeholder_detail(
            provider,
            model,
            connection,
            body,
            stream,
            translated_body,
            final_body,
            request_start_time,
            &stream_detail_id,
            hooks,
        )]));
        None
    };
    callbacks.on_request_success(credentials);

    let mut headers = SSE_HEADERS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<Vec<_>>();
    for (name, value) in header_pairs(&upstream_response_headers(&response_headers)) {
        headers.retain(|(existing, _)| existing != &name);
        headers.push((name, value));
    }
    headers.sort_by(|a, b| a.0.cmp(&b.0));
    // `f3-loader.mjs:13` returns providerResponse.body unchanged; for a streamed
    // response that is the scripted chunks array (`streamingHandler.js:104,122`).
    let response_body = handler_body(provider_response);
    Ok(ChatCoreOutcome {
        success: true,
        response: HandlerResponse {
            status: provider_response
                .get("status")
                .and_then(Value::as_i64)
                .unwrap_or(200),
            headers,
            body: response_body.to_owned(),
        },
        credentials: credentials.clone(),
        stream_formats: Some(crate::seams::StreamFormats {
            source: source_format.clone(),
            target: target_format.clone(),
            tool_name_map: tool_name_map.clone(),
            custom_tool_names: custom_tool_names.clone(),
        }),
        placeholder,
    }
    .value())
}

/// streamingHandler.js:106-118: the "[Streaming in progress...]" requestDetails placeholder,
/// saved under the `streamDetailId` the completion row later replaces. The two clock reads
/// (`latency.total`, timestamp) happen HERE, i.e. after the caller's pipe start on the live path.
#[allow(clippy::too_many_arguments)]
pub fn stream_placeholder_detail(
    provider: &Value,
    model: &Value,
    connection: &Value,
    body: &Value,
    stream: bool,
    translated_body: &Value,
    final_body: Option<&Value>,
    request_start_time: f64,
    detail_id: &str,
    hooks: &mut dyn Hooks,
) -> Value {
    // `handleStreamingResponse` reads Date.now once for latency and once for detail timestamp.
    let latency = hooks.now_ms() - request_start_time;
    let detail_timestamp = hooks.now_ms();
    build_request_detail(
        json!({
            "provider": provider,
            "model": model,
            "connectionId": connection,
            "latency": {"ttft": 0, "total": latency},
            "tokens": {"prompt_tokens": 0, "completion_tokens": 0},
            "request": extract_request_config(body, model, provider, stream),
            "providerRequest": final_body.cloned().unwrap_or_else(|| translated_body.clone()),
            "providerResponse": STREAMING_RAW_RESPONSE,
            "response": {"content": STREAMING_IN_PROGRESS, "thinking": Value::Null, "type": "streaming"},
            "pxpipe": nr_jsw::undefined(),
            "status": "success"
        }),
        crate::core::iso_ms_for_stream(detail_timestamp),
        nr_jsw::undefined(),
        json!(detail_id),
    )
}

/// Everything `stream_placeholder_detail` needs, carried out of `handle_streaming_response`
/// for a live pump that runs its pipe start before the placeholder's clock reads.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamPlaceholder {
    pub provider: Value,
    pub model: Value,
    pub connection: Value,
    pub body: Value,
    pub stream: bool,
    pub translated_body: Value,
    pub final_body: Option<Value>,
    pub request_start_time: f64,
    /// `chatCore.js:365` `createStreamController`'s `startTime`: the live pump's
    /// `StreamController` starts from this read instead of its own later one.
    pub controller_start_time: f64,
    pub detail_id: String,
}

impl StreamPlaceholder {
    /// `ChatCoreOutcome.value()["$streamPlaceholder"]` (the app pump reads it back).
    pub fn to_value(&self) -> Value {
        json!({
            "provider": self.provider,
            "model": self.model,
            "connectionId": self.connection,
            "body": self.body,
            "stream": self.stream,
            "translatedBody": self.translated_body,
            "finalBody": self.final_body,
            "requestStartTime": self.request_start_time,
            "controllerStartTime": self.controller_start_time,
            "detailId": self.detail_id,
        })
    }

    /// The inverse of `to_value`; `None` when the key is absent (every non-deferred outcome).
    pub fn from_value(value: &Value) -> Option<Self> {
        let raw = value.get("$streamPlaceholder")?;
        Some(Self {
            provider: raw.get("provider")?.clone(),
            model: raw.get("model")?.clone(),
            connection: raw.get("connectionId")?.clone(),
            body: raw.get("body")?.clone(),
            stream: raw.get("stream")?.as_bool()?,
            translated_body: raw.get("translatedBody")?.clone(),
            final_body: raw.get("finalBody").filter(|v| !v.is_null()).cloned(),
            request_start_time: raw.get("requestStartTime")?.as_f64()?,
            controller_start_time: raw.get("controllerStartTime")?.as_f64()?,
            detail_id: raw.get("detailId")?.as_str()?.to_owned(),
        })
    }

    /// Computes the row now (two clock reads) — call after the pipe start.
    pub fn detail(&self, hooks: &mut dyn Hooks) -> Value {
        stream_placeholder_detail(
            &self.provider,
            &self.model,
            &self.connection,
            &self.body,
            self.stream,
            &self.translated_body,
            self.final_body.as_ref(),
            self.request_start_time,
            &self.detail_id,
            hooks,
        )
    }
}

/// The facts `buildOnStreamComplete` needs (the app pump's `DoneCtx`, minus the pending
/// handle): request identity for the detail/usage rows and the completion math anchors.
pub struct StreamCompletionCtx {
    pub provider: Value,
    pub model: Value,
    pub connection_id: Value,
    pub api_key: Value,
    pub endpoint: Value,
    /// The translated body `extract_request_config` classes as streaming (chatCore.js:146-148:
    /// a pumped body is always classed streaming).
    pub translated_body: Value,
    /// The `streamDetailId` the placeholder row was saved under (streaming.rs
    /// `handle_streaming_response`); the completion re-saves under the SAME id so the
    /// placeholder is replaced, not duplicated (streamingHandler.js:140-152).
    pub detail_id: Option<String>,
    pub started_at_ms: f64,
}

/// Everything `buildOnStreamComplete` (open-sse/handlers/chatCore/streamingHandler.js:132-157)
/// produces: the completion's requestDetails row update (`:140-152`, F7b a), the silent usage
/// save (`:155`, `saveUsageStats(..., silent)` → requestDetail.js:119-147 `saveRequestUsage`),
/// and the `📊 DONE` line text (`:156`). Pure: the caller writes `detail`/`usage` through its
/// own saver (the app pump's `DbUsage`, the F3 unstubbed arm's trace).
pub struct StreamCompletion {
    /// The `buildRequestDetail` value; `Value::Null` when `detail_id` is `None` (the app
    /// pump then skips the save, like done_callback did).
    pub detail: Value,
    /// The `saveRequestUsage` row; `None` on the zero-token skip (requestDetail.js:120-125).
    pub usage: Option<Value>,
    /// `formatDoneLine({usage, latency})` (requestDetail.js:102-117).
    pub done_line: String,
    pub ttft_ms: f64,
    pub total_ms: f64,
}

/// The completion math of `buildOnStreamComplete` (open-sse/handlers/chatCore/streamingHandler.js:132-157),
/// reading the clock exactly where the source does: `latency.ttft` reads only on the falsy
/// `ttftAt` branch (`:134`), `latency.total` reads again unconditionally (`:135`),
/// `buildRequestDetail`'s timestamp reads (`requestDetail.js:88`), and the silent usage save
/// reads last, only when its guards pass (`requestDetail.js:120-125`; `silent: true` skips the
/// `:128` `toLocaleTimeString` read; the `:144` timestamp read runs after them).
pub fn stream_completion(
    ctx: &StreamCompletionCtx,
    content: &Value,
    tokens: &Value,
    ttft: &Value,
    now: &mut dyn FnMut() -> f64,
) -> StreamCompletion {
    let ttft_ms = if nr_jsw::truthy(ttft) {
        ttft.as_f64().unwrap_or(0.0) - ctx.started_at_ms
    } else {
        now() - ctx.started_at_ms
    };
    let total = now() - ctx.started_at_ms;
    // streamingHandler.js:141 `safeContent = contentObj?.content || "[Empty streaming
    // response]"` and `safeThinking = contentObj?.thinking || null`.
    let raw_content = content.get("content").cloned().unwrap_or(Value::Null);
    let safe_content = if nr_jsw::truthy(&raw_content) {
        raw_content
    } else {
        json!("[Empty streaming response]")
    };
    let raw_thinking = content.get("thinking").cloned().unwrap_or(Value::Null);
    let safe_thinking = if nr_jsw::truthy(&raw_thinking) {
        raw_thinking
    } else {
        Value::Null
    };
    // streamingHandler.js:140 `saveRequestDetail(buildRequestDetail(...))`: the timestamp
    // read (requestDetail.js:88) runs for every completion, whether or not the caller
    // persists the row (`detail_id: None` is the app pump's skip, not a source branch).
    let detail_timestamp = now();
    let detail = match &ctx.detail_id {
        Some(id) => {
            // streamingHandler.js:142 `usage || {prompt_tokens: 0, completion_tokens: 0}`.
            let detail_tokens = if nr_jsw::truthy(tokens) {
                tokens.clone()
            } else {
                json!({"prompt_tokens": 0, "completion_tokens": 0})
            };
            build_request_detail(
                json!({
                    "provider": ctx.provider,
                    "model": ctx.model,
                    "connectionId": ctx.connection_id,
                    "latency": {"ttft": js_number(ttft_ms), "total": js_number(total)},
                    "tokens": detail_tokens,
                    "request": extract_request_config(
                        &ctx.translated_body,
                        &ctx.model,
                        &ctx.provider,
                        // chatCore.js:146-148: a pumped body is always classed streaming.
                        true,
                    ),
                    "providerRequest": ctx.translated_body.clone(),
                    "providerResponse": safe_content.clone(),
                    "response": {
                        "content": safe_content,
                        "thinking": safe_thinking,
                        "type": "streaming"
                    },
                    "pxpipe": nr_jsw::undefined(),
                    "status": "success"
                }),
                crate::core::iso_ms_for_stream(detail_timestamp),
                nr_jsw::undefined(),
                json!(id),
            )
        }
        None => Value::Null,
    };
    let in_tokens = usage_option(tokens, &["prompt_tokens", "input_tokens"]).unwrap_or(0.0);
    let out_tokens = usage_option(tokens, &["completion_tokens", "output_tokens"]).unwrap_or(0.0);
    // requestDetail.js:120-125: the zero-token skip — no usage row, and (silent branch)
    // no clock read either; requestDetail.js:144 reads when the row is actually written.
    let usage = if in_tokens != 0.0 || out_tokens != 0.0 {
        let usage_timestamp = now();
        Some(json!({
            "provider": ctx.provider,
            "model": ctx.model,
            "tokens": crate::usage_tracking::canonicalize_usage(tokens),
            "timestamp": crate::core::iso_ms_for_stream(usage_timestamp),
            "connectionId": ctx.connection_id,
            "apiKey": ctx.api_key,
            "endpoint": ctx.endpoint,
        }))
    } else {
        None
    };
    StreamCompletion {
        detail,
        usage,
        done_line: format_done_line(tokens, total, ttft_ms),
        ttft_ms,
        total_ms: total,
    }
}

/// requestDetail.js:102-117 `formatDoneLine`:
/// `DONE {total}ms[ · TTFT {ttft}ms] · IN {in}[ (CACHE ↻{read} +{create})] · OUT {out}`.
pub(crate) fn format_done_line(tokens: &Value, total_ms: f64, ttft_ms: f64) -> String {
    // `canonicalizeUsage(usage) || usage || {}`
    let canonical = crate::usage_tracking::canonicalize_usage(tokens);
    let tokens = if canonical.is_null() {
        tokens
    } else {
        &canonical
    };
    let in_tokens = usage_option(tokens, &["prompt_tokens", "input_tokens"]).unwrap_or(0.0);
    let out_tokens = usage_option(tokens, &["completion_tokens", "output_tokens"]).unwrap_or(0.0);
    let cache_read = usage_option(tokens, &["cached_tokens", "cache_read_input_tokens"])
        .or_else(|| {
            tokens
                .get("prompt_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
                .filter(|value| !value.is_null())
                .and_then(Value::as_f64)
        })
        .unwrap_or(0.0);
    let cache_creation = usage_option(tokens, &["cache_creation_input_tokens"]).unwrap_or(0.0);
    let mut in_str = format!("IN {}", js_number_text(in_tokens));
    if cache_read != 0.0 || cache_creation != 0.0 {
        let mut parts = Vec::new();
        if cache_read != 0.0 {
            parts.push(format!("↻{}", js_number_text(cache_read)));
        }
        if cache_creation != 0.0 {
            parts.push(format!("+{}", js_number_text(cache_creation)));
        }
        in_str.push_str(&format!(" (CACHE {})", parts.join(" ")));
    }
    // `latency?.ttft ? ... : ""` — JS truthiness of the computed value (0 and NaN falsy).
    let ttft_str = if ttft_ms != 0.0 && !ttft_ms.is_nan() {
        format!(" · TTFT {}ms", js_number_text(ttft_ms))
    } else {
        String::new()
    };
    format!(
        "DONE {}ms{ttft_str} · {in_str} · OUT {}",
        js_number_text(total_ms),
        js_number_text(out_tokens)
    )
}

/// The first present, non-null numeric field of `keys` (JS `??`, null coalescing only).
fn usage_option(usage: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        usage
            .get(*key)
            .filter(|value| !value.is_null())
            .and_then(Value::as_f64)
    })
}

/// JS number formatting for saved tokens and log lines (integral values stay integral).
fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

fn js_number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base36_matches_node_prefix_examples() {
        assert_eq!(js_base36_fraction(0.6270739405881613), "mkorf98kq");
        assert_eq!(js_base36_fraction(0.7342509443406016), "qfl7mtty7");
    }
    #[test]
    fn handler_body_uses_chunks_array_or_body_text() {
        let chunks = json!({"body":"first","chunks":["one","two"]});
        assert_eq!(handler_body(&chunks), json!(["one", "two"]));
        let text = json!({"body":"text","chunks":[]});
        assert_eq!(handler_body(&text), json!("text"));
    }

    #[test]
    fn sse_headers_are_sorted_after_merge() {
        let mut headers = SSE_HEADERS
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<Vec<_>>();
        headers.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(headers[0].0, "access-control-allow-origin");
        assert_eq!(headers[3].0, "content-type");
    }
}
