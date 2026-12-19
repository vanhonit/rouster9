//! Port of `open-sse/utils/stream.js` (`createSSEStream` and its two factories), statement by
//! statement in source order (ADR-050, F5). A `TransformStream` becomes [`SseStream`]: the
//! runtime calls [`SseStream::transform`] once per upstream chunk, [`SseStream::flush`] when the
//! upstream ends, and [`SseStream::on_timer`] when the timer armed through [`Hooks::set_timer`]
//! fires. What the original passes to `controller.enqueue` is pushed to `out` as text (the
//! original encodes it with a shared `TextEncoder`; the bytes are that text's UTF-8).
//!
//! Effects go through [`SseIo`]: `Date.now()` is `hooks.now_ms()`, `setTimeout`/`clearTimeout`
//! are `hooks.set_timer`/`hooks.clear_timer`, `reqLogger?.x?.(..)` is `req_logger.record("x",
//! [..])`, `trackPendingRequest`/`appendRequestLog` go to the [`UsageStore`], `dbg(tag, msg)`
//! (`open-sse/utils/debugLog.js`) goes to `dbg`, and `onStreamComplete` to `on_stream_complete`.
use crate::seams::{Hooks, RequestTrace, UsageStore};
use crate::usage_tracking::{
    add_buffer_to_usage, estimate_usage, extract_usage, filter_usage_for_format, has_valid_usage,
    log_usage, merge_usage,
};
use nr_xlate_shared::{
    concerns_reasoning, providers_registry, translator_index, utils_opencode_fingerprint,
    utils_responses_stream_helpers, utils_stream_helpers,
};
use serde_json::{Map, Value, json};

/// stream.js:23-26 `STREAM_MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamMode {
    Translate,
    Passthrough,
}

/// `open-sse/translator/formats.js` values this module compares against.
mod formats {
    pub const OPENAI: &str = "openai";
    pub const OPENAI_RESPONSES: &str = "openai-responses";
    pub const OLLAMA: &str = "ollama";
}

/// stream.js:31.
const PENDING_COMPLETION_FLUSH_MS: f64 = 3000.0;

/// The options object of `createSSEStream` (stream.js:47-62). JS values stay `Value`s so
/// `null`/`undefined` and the original's truthiness tests carry over; `toolNameMap` is a JS
/// `Map` in the shared crate's `{"$map": [[k, v], ...]}` form.
#[derive(Clone, Debug)]
pub struct SseStreamOptions {
    pub mode: StreamMode,
    pub target_format: Value,
    pub source_format: Value,
    pub provider: Value,
    pub tool_name_map: Value,
    pub custom_tool_names: Value,
    pub model: Value,
    pub connection_id: Value,
    pub body: Value,
    pub api_key: Value,
    pub credentials: Value,
    /// `isDebugEnabled` of `open-sse/utils/debugLog.js` (`NODE_ENV !== "production"`).
    pub debug_enabled: bool,
}

impl SseStreamOptions {
    /// `createSSETransformStreamWithLogger` (stream.js:593-609); `reqLogger` and
    /// `onStreamComplete` are the [`SseIo`] members.
    #[allow(clippy::too_many_arguments)]
    pub fn translate(
        target_format: Value,
        source_format: Value,
        provider: Value,
        tool_name_map: Value,
        model: Value,
        connection_id: Value,
        body: Value,
        api_key: Value,
        custom_tool_names: Value,
        credentials: Value,
        debug_enabled: bool,
    ) -> Self {
        Self {
            mode: StreamMode::Translate,
            target_format,
            source_format,
            provider,
            tool_name_map,
            custom_tool_names,
            model,
            connection_id,
            body,
            api_key,
            credentials,
            debug_enabled,
        }
    }

    /// `createPassthroughStreamWithLogger` (stream.js:611-623).
    pub fn passthrough(
        provider: Value,
        model: Value,
        connection_id: Value,
        body: Value,
        api_key: Value,
        tool_name_map: Value,
        debug_enabled: bool,
    ) -> Self {
        Self {
            mode: StreamMode::Passthrough,
            target_format: nr_jsw::undefined(),
            source_format: nr_jsw::undefined(),
            provider,
            tool_name_map,
            custom_tool_names: Value::Null,
            model,
            connection_id,
            body,
            api_key,
            credentials: Value::Null,
            debug_enabled,
        }
    }
}

/// The effects of one call into the stream.
pub struct SseIo<'a> {
    pub hooks: &'a mut dyn Hooks,
    pub usage: &'a mut dyn UsageStore,
    /// `reqLogger` (`None` for `null`).
    pub req_logger: Option<&'a mut dyn RequestTrace>,
    /// `dbg(tag, msg)`.
    pub dbg: &'a mut dyn FnMut(&str, &str),
    /// `onStreamComplete({content, thinking}, usage, ttftAt)`.
    pub on_stream_complete: Option<&'a mut dyn FnMut(Value, Value, Value)>,
    /// `getTimeString()` for `logUsage`'s verbose line.
    pub time_string: &'a mut dyn FnMut() -> String,
    /// `onTerminal` of the stream factories (`stream.js:61`; `chatCore.js:563` passes
    /// `trackDone`): fired by `finalizeStream` and the three transform-loop terminal sites.
    pub on_terminal: Option<&'a mut dyn FnMut()>,
}

impl SseIo<'_> {
    /// `reqLogger?.[method]?.(text)`.
    fn log(&mut self, method: &str, text: &str) {
        if let Some(logger) = self.req_logger.as_deref_mut() {
            logger.record(method, json!([text]));
        }
    }

    /// `onTerminal?.()` (stream.js:188,:285,:345,:468 and finalizeStream's :116).
    fn terminal(&mut self) {
        if let Some(on_terminal) = self.on_terminal.as_deref_mut() {
            on_terminal();
        }
    }
}

/// `new TextDecoder("utf-8", { fatal: false })` used with `{ stream: true }` (stream.js:74):
/// an incomplete trailing sequence waits for the next chunk, an invalid sequence decodes to
/// U+FFFD per maximal subpart (WHATWG, which `Utf8Error::error_len` follows), and a leading
/// BOM is dropped once per stream.
#[derive(Debug, Default)]
struct StreamDecoder {
    pending: Vec<u8>,
    bom_seen: bool,
}

impl StreamDecoder {
    fn decode(&mut self, bytes: &[u8], stream: bool) -> String {
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut out = String::new();
        let mut rest: &[u8] = &input;
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.push_str(text);
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    out.push_str(std::str::from_utf8(&rest[..valid]).unwrap_or_default());
                    match error.error_len() {
                        Some(length) => {
                            out.push('\u{FFFD}');
                            rest = &rest[valid + length..];
                        }
                        None => {
                            if stream {
                                self.pending = rest[valid..].to_vec();
                            } else {
                                out.push('\u{FFFD}');
                            }
                            break;
                        }
                    }
                }
            }
        }
        if !self.bom_seen && !out.is_empty() {
            self.bom_seen = true;
            if let Some(stripped) = out.strip_prefix('\u{FEFF}') {
                out = stripped.to_owned();
            }
        }
        if !stream {
            self.bom_seen = false;
        }
        out
    }
}

/// `createSSEStream` state (stream.js:64-106).
pub struct SseStream {
    options: SseStreamOptions,
    buffer: String,
    usage: Value,
    seen_tool_call_ids: Value,
    decoder: StreamDecoder,
    state: Value,
    total_content_length: f64,
    accumulated_content: String,
    accumulated_thinking: String,
    ttft_at: Value,
    sse_line_count: u64,
    sse_emitted_count: u64,
    event_type_counts: Vec<(String, u64)>,
    current_open_ai_responses_event: Value,
    open_ai_responses_terminal_seen: bool,
    open_ai_responses_done_sent: bool,
    stream_done_sent: bool,
    finalized: bool,
    completion_flush_timer: Option<u64>,
    lift_aliases: bool,
}

/// `v[key]`, undefined for a missing key or a value without properties.
fn get(value: &Value, key: &str) -> Value {
    match value {
        Value::Object(map) if !nr_jsw::is_undefined(value) => {
            map.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
        }
        _ => nr_jsw::undefined(),
    }
}

/// `v?.[0]` of an array (a string's characters carry none of the properties read here).
fn first(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.first().cloned().unwrap_or_else(nr_jsw::undefined),
        _ => nr_jsw::undefined(),
    }
}

/// `v === s` for a string constant.
fn is(value: &Value, text: &str) -> bool {
    value.as_str() == Some(text)
}

/// `v.length` as a number: UTF-16 units of a string, items of an array, else `undefined`
/// (NaN once added).
fn js_length(value: &Value) -> f64 {
    match value {
        Value::String(text) => text.encode_utf16().count() as f64,
        Value::Array(items) => items.len() as f64,
        _ => f64::NAN,
    }
}

/// `str += v`.
fn concat(target: &mut String, value: &Value) {
    target.push_str(&nr_jsw::js_to_string(value));
}

/// `trimmed.startsWith("data:") && trimmed.slice(5).trim() === "[DONE]"`.
fn is_done_line(trimmed: &str) -> bool {
    trimmed
        .strip_prefix("data:")
        .is_some_and(|rest| nr_jsw::trim(rest) == "[DONE]")
}

/// A JS number written as JSON (an integral double as an integer).
fn number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return json!(value as i64);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// `formatSSE(data, format)`; the shared port answers a string.
fn format_sse(data: Value, format: &Value) -> Result<String, String> {
    let text = utils_stream_helpers::format_sse(data, format.clone())?;
    Ok(text.as_str().unwrap_or_default().to_owned())
}

/// `for (const x of v)`: an array yields its items, a string its characters (none of which
/// carries the properties read here), anything else throws `TypeError: not iterable`.
fn iterate(value: &Value) -> Result<Vec<Value>, String> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(text.chars().map(|c| Value::String(c.to_string())).collect()),
        _ => Err("TypeError: object is not iterable".into()),
    }
}

/// `map?.size` truthiness of a JS `Map` in `{"$map": [...]}` form.
fn map_size_truthy(map: &Value) -> bool {
    match map.get("$map").and_then(Value::as_array) {
        Some(pairs) => !pairs.is_empty(),
        None => nr_jsw::truthy(&get(map, "size")),
    }
}

/// `Object.entries` order: array-index keys ascending, then the rest in insertion order.
fn js_entry_order(entries: &[(String, u64)]) -> Vec<(String, u64)> {
    let index = |key: &str| -> Option<u64> {
        let canonical = key == "0" || (!key.starts_with('0') && !key.is_empty());
        if !canonical || !key.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        key.parse::<u64>().ok().filter(|n| *n < u64::from(u32::MAX))
    };
    let mut ordered = entries.to_vec();
    ordered.sort_by_key(|(key, _)| index(key).unwrap_or(u64::MAX));
    ordered
}

impl SseStream {
    /// `createSSEStream(options)` (stream.js:47-106).
    pub fn new(options: SseStreamOptions) -> Result<Self, String> {
        // stream.js:76-84.
        let state = if options.mode == StreamMode::Translate {
            let initial = translator_index::init_state(options.source_format.clone())?;
            let mut state = match initial {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            let custom = if nr_jsw::truthy(&options.custom_tool_names) {
                options.custom_tool_names.clone()
            } else {
                json!([])
            };
            let mut unique: Vec<Value> = Vec::new();
            for name in iterate(&custom)? {
                if !unique.contains(&name) {
                    unique.push(name);
                }
            }
            let session = get(&options.credentials, "_clientSessionId");
            let session = if nr_jsw::truthy(&session) {
                session
            } else {
                Value::Null
            };
            state.insert("provider".into(), options.provider.clone());
            state.insert("toolNameMap".into(), options.tool_name_map.clone());
            state.insert("customToolNames".into(), json!({ "$set": unique }));
            state.insert("model".into(), options.model.clone());
            state.insert("sessionId".into(), session);
            state.insert("targetFormat".into(), options.target_format.clone());
            Value::Object(state)
        } else {
            Value::Null
        };
        // stream.js:106.
        let provider_id = nr_jsw::js_to_string(&options.provider);
        let quirk = get(
            &get(&providers_registry::provider(&provider_id), "quirks"),
            "reasoningAliasFields",
        );
        let lift_aliases = options.mode == StreamMode::Passthrough && nr_jsw::truthy(&quirk);
        Ok(Self {
            options,
            buffer: String::new(),
            usage: Value::Null,
            seen_tool_call_ids: json!({ "$map": [] }),
            decoder: StreamDecoder::default(),
            state,
            total_content_length: 0.0,
            accumulated_content: String::new(),
            accumulated_thinking: String::new(),
            ttft_at: Value::Null,
            sse_line_count: 0,
            sse_emitted_count: 0,
            event_type_counts: Vec::new(),
            current_open_ai_responses_event: Value::Null,
            open_ai_responses_terminal_seen: false,
            open_ai_responses_done_sent: false,
            stream_done_sent: false,
            finalized: false,
            completion_flush_timer: None,
            lift_aliases,
        })
    }

    fn is_passthrough(&self) -> bool {
        self.options.mode == StreamMode::Passthrough
    }

    /// `finalizeStream` (stream.js:110-135).
    fn finalize_stream(&mut self, io: &mut SseIo<'_>) {
        // stream.js:111-113.
        if let Some(timer) = self.completion_flush_timer.take() {
            io.hooks.clear_timer(timer);
        }
        if self.finalized {
            return;
        }
        self.finalized = true;
        // stream.js:116: `onTerminal?.()` (chatCore.js:563 passes `trackDone`), after the
        // timer clear and the finalized guard, before the usage tail.
        io.terminal();
        // stream.js:115-116.
        let is_passthrough = self.is_passthrough();
        let mut final_usage = if is_passthrough {
            self.usage.clone()
        } else {
            get(&self.state, "usage")
        };
        // stream.js:118-121.
        if !has_valid_usage(&final_usage) && self.total_content_length > 0.0 {
            let format = if is_passthrough {
                json!(formats::OPENAI)
            } else {
                self.options.source_format.clone()
            };
            final_usage = estimate_usage(&self.options.body, self.total_content_length, &format);
            if is_passthrough {
                self.usage = final_usage.clone();
            } else {
                nr_jsw::set(&mut self.state, "usage", final_usage.clone());
            }
        }
        // stream.js:123-127.
        if has_valid_usage(&final_usage) {
            let provider = if is_passthrough {
                self.options.provider.clone()
            } else {
                let provider = get(&self.state, "provider");
                if nr_jsw::truthy(&provider) {
                    provider
                } else {
                    self.options.target_format.clone()
                }
            };
            let time = (io.time_string)();
            log_usage(&provider, &final_usage, &self.options.connection_id, &time);
        } else {
            io.usage.append_request_log(json!([{
                "model": self.options.model.clone(),
                "provider": self.options.provider.clone(),
                "connectionId": self.options.connection_id.clone(),
                "tokens": null,
                "status": "200 OK",
            }]));
        }
        // stream.js:129-134.
        if let Some(complete) = io.on_stream_complete.as_deref_mut() {
            let content = json!({
                "content": self.accumulated_content.clone(),
                "thinking": self.accumulated_thinking.clone(),
            });
            complete(content, final_usage, self.ttft_at.clone());
        }
    }

    /// `flushPendingCompletion` (stream.js:139-149).
    fn flush_pending_completion(
        &mut self,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        let completed = translator_index::translate_response(
            self.options.target_format.clone(),
            self.options.source_format.clone(),
            Value::Null,
            &mut self.state,
        )?;
        let items = match completed {
            Value::Array(items) => items,
            _ => Vec::new(),
        };
        for item in items {
            if item.is_null() || nr_jsw::is_undefined(&item) {
                continue;
            }
            let output = format_sse(item, &self.options.source_format)?;
            io.log("appendConvertedChunk", &output);
            out.push(output);
            self.sse_emitted_count += 1;
        }
        self.finalize_stream(io);
        Ok(())
    }

    /// `formatIncompleteOpenAIResponsesStreamFailure` (`responsesStreamHelpers.js:33-48`).
    fn incomplete_responses_failure(io: &mut SseIo<'_>) -> Result<String, String> {
        let id = format!("resp_{}", nr_jsw::number_to_string(io.hooks.now_ms()));
        let data = json!({
            "event": "response.failed",
            "data": {
                "type": "response.failed",
                "response": {
                    "id": id,
                    "status": "failed",
                    "error": {
                        "type": "stream_error",
                        "code": "stream_disconnected",
                        "message": "stream closed before response.completed",
                    },
                },
            },
        });
        format_sse(data, &json!(formats::OPENAI_RESPONSES))
    }

    /// `transform(chunk, controller)` (stream.js:152-472).
    pub fn transform(
        &mut self,
        chunk: &[u8],
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        // stream.js:153-159.
        if !nr_jsw::truthy(&self.ttft_at) {
            self.ttft_at = number(io.hooks.now_ms());
        }
        let text = self.decoder.decode(chunk, true);
        self.buffer.push_str(&text);
        io.log("appendProviderChunk", &text);
        let mut lines: Vec<String> = self.buffer.split('\n').map(ToOwned::to_owned).collect();
        self.buffer = lines.pop().unwrap_or_default();
        // stream.js:161.
        for line in lines {
            let trimmed = nr_jsw::trim(&line).to_owned();
            // stream.js:163-169.
            if self.options.debug_enabled && !trimmed.is_empty() {
                self.sse_line_count += 1;
                if let Some(rest) = trimmed.strip_prefix("event:") {
                    let event = nr_jsw::trim(rest).to_owned();
                    match self.event_type_counts.iter_mut().find(|(k, _)| *k == event) {
                        Some(entry) => entry.1 += 1,
                        None => self.event_type_counts.push((event, 1)),
                    }
                }
            }
            // stream.js:172-174.
            let responses_target = is(&self.options.target_format, formats::OPENAI_RESPONSES);
            // Kept nested to mirror stream.js:172-174 and stay on Rust 2021 (no let chains).
            #[expect(
                clippy::collapsible_if,
                reason = "source-order port of stream.js:172-174"
            )]
            if self.options.mode == StreamMode::Translate && responses_target {
                if let Some(rest) = trimmed.strip_prefix("event:") {
                    self.current_open_ai_responses_event = json!(nr_jsw::trim(rest));
                }
            }
            // stream.js:177-318.
            if self.is_passthrough() {
                self.passthrough_line(&line, &trimmed, io, out);
                continue;
            }
            // stream.js:320-471.
            self.translate_line(&trimmed, io, out)?;
        }
        Ok(())
    }

    /// The passthrough body of the line loop (stream.js:177-318).
    fn passthrough_line(
        &mut self,
        line: &str,
        trimmed: &str,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
    ) {
        // stream.js:178-180.
        let mut output = String::new();
        let mut injected_usage = false;
        let mut responses_terminal = false;
        // stream.js:183-190: the upstream already sent the sentinel; flush() must not append
        // a second one, and the passthrough `[DONE]` is the first transform-loop terminal.
        if is_done_line(trimmed) {
            self.stream_done_sent = true;
            // stream.js:188.
            io.terminal();
        }
        // stream.js:185-303.
        if trimmed.starts_with("data:") && !is_done_line(trimmed) {
            // The try block: a throw skips the line silently (stream.js:297-302).
            match self.passthrough_data(trimmed, io) {
                Ok(Some((rewritten, terminal))) => {
                    responses_terminal = terminal;
                    if let Some(text) = rewritten {
                        output = text;
                        injected_usage = true;
                    }
                }
                Ok(None) | Err(_) => return,
            }
        }
        // stream.js:305-311.
        if !injected_usage {
            output = match line.strip_prefix("data:") {
                Some(rest) if !line.starts_with("data: ") => format!("data: {rest}\n"),
                _ => format!("{line}\n"),
            };
        }
        // stream.js:313-317.
        io.log("appendConvertedChunk", &output);
        out.push(output);
        if responses_terminal {
            self.finalize_stream(io);
        }
    }

    /// The `try` block of stream.js:186-296. `Ok(None)` is the `continue` of stream.js:259;
    /// `Ok(Some((output, responsesTerminal)))` carries the rewritten line when one was built.
    fn passthrough_data(
        &mut self,
        trimmed: &str,
        io: &mut SseIo<'_>,
    ) -> Result<Option<(Option<String>, bool)>, String> {
        // stream.js:187.
        let payload = nr_jsw::trim(&trimmed[5..]);
        let mut parsed: Value =
            serde_json::from_str(payload).map_err(|e| format!("SyntaxError: {e}"))?;
        // stream.js:189.
        let id_fixed = utils_stream_helpers::fix_invalid_id(&mut parsed)?;
        let id_fixed = nr_jsw::truthy(&id_fixed);
        // stream.js:194.
        let tool_call_id_fixed = utils_stream_helpers::ensure_stream_tool_call_ids(
            &mut parsed,
            &mut self.seen_tool_call_ids,
        )?;
        let tool_call_id_fixed = nr_jsw::truthy(&tool_call_id_fixed);
        // stream.js:200-207.
        let mut tool_name_restored = false;
        if map_size_truthy(&self.options.tool_name_map) {
            let restored = utils_opencode_fingerprint::restore_tool_names(
                parsed.clone(),
                self.options.tool_name_map.clone(),
            )?;
            if restored != parsed {
                parsed = restored;
                tool_name_restored = true;
            }
        }
        // stream.js:210-214.
        let mut fields_injected = false;
        if !nr_jsw::is_undefined(&get(&parsed, "choices")) {
            if !nr_jsw::truthy(&get(&parsed, "object")) {
                nr_jsw::set(&mut parsed, "object", json!("chat.completion.chunk"));
                fields_injected = true;
            }
            if !nr_jsw::truthy(&get(&parsed, "created")) {
                let created = (io.hooks.now_ms() / 1000.0).floor();
                nr_jsw::set(&mut parsed, "created", number(created));
                fields_injected = true;
            }
        }
        // stream.js:217-220. Kept nested to retain the source's separate presence/delete steps.
        #[expect(
            clippy::collapsible_if,
            reason = "source-order port of stream.js:217-220"
        )]
        if let Some(map) = parsed.as_object_mut() {
            if map.shift_remove("prompt_filter_results").is_some() {
                fields_injected = true;
            }
        }
        // stream.js:221-228 (`choice.content_filter_results` throws on a null choice).
        if nr_jsw::truthy(&get(&parsed, "choices")) {
            for choice in iterate(&get(&parsed, "choices"))? {
                if choice.is_null() {
                    return Err("TypeError: Cannot read properties of null".into());
                }
            }
            if let Some(choices) = parsed.get_mut("choices").and_then(Value::as_array_mut) {
                for choice in choices {
                    let removed = choice
                        .as_object_mut()
                        .and_then(|map| map.shift_remove("content_filter_results"));
                    if removed.is_some() {
                        fields_injected = true;
                    }
                }
            }
        }
        // stream.js:232-242.
        if self.lift_aliases && nr_jsw::truthy(&get(&parsed, "choices")) {
            iterate(&get(&parsed, "choices"))?;
            if let Some(choices) = parsed.get_mut("choices").and_then(Value::as_array_mut) {
                for choice in choices {
                    let delta = get(choice, "delta");
                    if nr_jsw::truthy(&delta) {
                        let lifted = concerns_reasoning::lift_reasoning_aliases(delta.clone())?;
                        if lifted != delta {
                            nr_jsw::set(choice, "delta", lifted);
                            fields_injected = true;
                        }
                    }
                }
            }
        }
        // stream.js:249-256.
        if nr_jsw::truthy(&get(&parsed, "choices")) {
            iterate(&get(&parsed, "choices"))?;
            if let Some(choices) = parsed.get_mut("choices").and_then(Value::as_array_mut) {
                for choice in choices {
                    let delta = choice.get_mut("delta").and_then(Value::as_object_mut);
                    let Some(delta) = delta else { continue };
                    let empty = delta
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty);
                    if empty {
                        delta.shift_remove("tool_calls");
                        fields_injected = true;
                    }
                }
            }
        }
        // stream.js:258-260.
        let openai = json!(formats::OPENAI);
        let valuable = utils_stream_helpers::has_valuable_content(parsed.clone(), openai.clone())?;
        if !nr_jsw::truthy(&valuable) {
            return Ok(None);
        }
        // stream.js:262-272.
        let delta = get(&first(&get(&parsed, "choices")), "delta");
        let content = get(&delta, "content");
        let reasoning = get(&delta, "reasoning_content");
        if let Some(text) = content.as_str().filter(|t| !t.is_empty()) {
            self.total_content_length += text.encode_utf16().count() as f64;
            self.accumulated_content.push_str(text);
        }
        if let Some(text) = reasoning.as_str().filter(|t| !t.is_empty()) {
            self.total_content_length += text.encode_utf16().count() as f64;
            self.accumulated_thinking.push_str(text);
        }
        // stream.js:274-277.
        let extracted = extract_usage(&parsed);
        if nr_jsw::truthy(&extracted) {
            self.usage = merge_usage(&self.usage, &extracted);
        }
        // stream.js:285: a passthrough Claude `message_stop` also stops the activity
        // indicator without finalizing usage early.
        if is(&get(&parsed, "type"), "message_stop") {
            io.terminal();
        }
        // stream.js:279.
        let terminal = utils_responses_stream_helpers::is_open_ai_responses_terminal_event(
            self.current_open_ai_responses_event.clone(),
            parsed.clone(),
        )?;
        let responses_terminal = nr_jsw::truthy(&terminal);
        // stream.js:281-296.
        let finish_reason = get(&first(&get(&parsed, "choices")), "finish_reason");
        let is_finish_chunk = nr_jsw::truthy(&finish_reason);
        let output = if is_finish_chunk && !has_valid_usage(&get(&parsed, "usage")) {
            let length = self.total_content_length;
            let estimated = estimate_usage(&self.options.body, length, &openai);
            let filtered = filter_usage_for_format(&estimated, &openai);
            nr_jsw::set(&mut parsed, "usage", filtered);
            self.usage = estimated;
            Some(format!("data: {}\n", nr_jsw::stringify(&parsed)))
        } else if is_finish_chunk && nr_jsw::truthy(&self.usage) {
            let buffered = add_buffer_to_usage(&self.usage);
            let filtered = filter_usage_for_format(&buffered, &openai);
            nr_jsw::set(&mut parsed, "usage", filtered);
            Some(format!("data: {}\n", nr_jsw::stringify(&parsed)))
        } else if id_fixed || fields_injected || tool_call_id_fixed || tool_name_restored {
            Some(format!("data: {}\n", nr_jsw::stringify(&parsed)))
        } else {
            None
        };
        Ok(Some((output, responses_terminal)))
    }

    /// The translate body of the line loop (stream.js:320-471).
    fn translate_line(
        &mut self,
        trimmed: &str,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        let target = self.options.target_format.clone();
        let source = self.options.source_format.clone();
        // stream.js:321-324.
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut stdout = String::new();
        let line = json!(trimmed);
        let parsed = utils_stream_helpers::parse_sse_line(line, target.clone(), &mut stdout);
        print!("{stdout}");
        let parsed = parsed?;
        if !nr_jsw::truthy(&parsed) {
            return Ok(());
        }
        // stream.js:327-335.
        let is_responses_stream = is(&target, formats::OPENAI_RESPONSES);
        let keeps_responses_format = is_responses_stream && is(&source, formats::OPENAI_RESPONSES);
        let event_name = if is_responses_stream {
            utils_responses_stream_helpers::get_open_ai_responses_event_name(
                self.current_open_ai_responses_event.clone(),
                parsed.clone(),
            )?
        } else {
            Value::Null
        };
        if is_responses_stream {
            let terminal = utils_responses_stream_helpers::is_open_ai_responses_terminal_event(
                event_name.clone(),
                parsed.clone(),
            )?;
            if nr_jsw::truthy(&terminal) {
                self.open_ai_responses_terminal_seen = true;
            }
        }
        // stream.js:344-346: stop the activity indicator without closing the transport or
        // finalizing usage early — done sentinel, Claude `message_stop`, or a seen Responses
        // terminal event.
        if nr_jsw::truthy(&get(&parsed, "done"))
            || is(&get(&parsed, "type"), "message_stop")
            || self.open_ai_responses_terminal_seen
        {
            io.terminal();
        }
        // stream.js:339-365.
        if nr_jsw::truthy(&get(&parsed, "done")) && !is(&target, formats::OLLAMA) {
            if is(&target, formats::OPENAI)
                && is(&source, formats::OPENAI_RESPONSES)
                && nr_jsw::truthy(&get(&self.state, "completionPending"))
                && !nr_jsw::truthy(&get(&self.state, "completedSent"))
            {
                self.flush_pending_completion(io, out)?;
            }
            if keeps_responses_format && !self.open_ai_responses_terminal_seen {
                let failed = Self::incomplete_responses_failure(io)?;
                io.log("appendConvertedChunk", &failed);
                out.push(failed);
                self.open_ai_responses_terminal_seen = true;
                self.sse_emitted_count += 1;
            }
            if keeps_responses_format && !self.stream_done_sent {
                let done = "data: [DONE]\n\n".to_owned();
                io.log("appendConvertedChunk", &done);
                out.push(done);
            }
            self.stream_done_sent = true;
            if keeps_responses_format {
                self.open_ai_responses_done_sent = true;
            }
            return Ok(());
        }
        // stream.js:368-376 (Claude content and thinking).
        let delta = get(&parsed, "delta");
        let text = get(&delta, "text");
        if nr_jsw::truthy(&text) {
            self.total_content_length += js_length(&text);
            concat(&mut self.accumulated_content, &text);
        }
        let thinking = get(&delta, "thinking");
        if nr_jsw::truthy(&thinking) {
            self.total_content_length += js_length(&thinking);
            concat(&mut self.accumulated_thinking, &thinking);
        }
        // stream.js:379-387 (OpenAI content and reasoning).
        let openai_delta = get(&first(&get(&parsed, "choices")), "delta");
        let content = get(&openai_delta, "content");
        if nr_jsw::truthy(&content) {
            self.total_content_length += js_length(&content);
            concat(&mut self.accumulated_content, &content);
        }
        let reasoning = get(&openai_delta, "reasoning_content");
        if nr_jsw::truthy(&reasoning) {
            self.total_content_length += js_length(&reasoning);
            concat(&mut self.accumulated_thinking, &reasoning);
        }
        // stream.js:390-402 (Gemini parts).
        let candidate = first(&get(&parsed, "candidates"));
        let parts = get(&get(&candidate, "content"), "parts");
        if nr_jsw::truthy(&parts) {
            for part in iterate(&parts)? {
                let part_text = get(&part, "text");
                if let Some(value) = part_text.as_str().filter(|t| !t.is_empty()) {
                    self.total_content_length += value.encode_utf16().count() as f64;
                    if get(&part, "thought") == Value::Bool(true) {
                        self.accumulated_thinking.push_str(value);
                    } else {
                        self.accumulated_content.push_str(value);
                    }
                }
            }
        }
        // stream.js:405-406.
        let extracted = extract_usage(&parsed);
        if nr_jsw::truthy(&extracted) {
            let merged = merge_usage(&get(&self.state, "usage"), &extracted);
            nr_jsw::set(&mut self.state, "usage", merged);
        }
        // stream.js:409-418.
        if keeps_responses_format && nr_jsw::truthy(&event_name) {
            let framed = json!({ "event": event_name, "data": parsed });
            let output = format_sse(framed, &source)?;
            io.log("appendConvertedChunk", &output);
            out.push(output);
            self.current_open_ai_responses_event = Value::Null;
            self.sse_emitted_count += 1;
            if self.open_ai_responses_terminal_seen {
                self.finalize_stream(io);
            }
            return Ok(());
        }
        // stream.js:420.
        self.current_open_ai_responses_event = Value::Null;
        // stream.js:423. stream.js:426-431 (`translated._openaiIntermediate`) is not ported:
        // the property lives on the array the pivot returns, which the shared
        // `translate_response` cannot carry (its index.js:246 note); it only feeds
        // `appendOpenAIChunk` log rows.
        let translated = translator_index::translate_response(
            target.clone(),
            source.clone(),
            parsed,
            &mut self.state,
        )?;
        // stream.js:433-458.
        if let Value::Array(items) = translated {
            for item in items {
                self.emit_translated_item(item, &source, io, out)?;
            }
        }
        // stream.js:463-470.
        if is(&target, formats::OPENAI)
            && is(&source, formats::OPENAI_RESPONSES)
            && nr_jsw::truthy(&get(&self.state, "completionPending"))
            && !nr_jsw::truthy(&get(&self.state, "completedSent"))
            && self.completion_flush_timer.is_none()
        {
            let timer = io.hooks.set_timer(PENDING_COMPLETION_FLUSH_MS);
            self.completion_flush_timer = Some(timer);
        }
        Ok(())
    }

    /// One item of the transform-time loop (stream.js:434-457).
    fn emit_translated_item(
        &mut self,
        mut item: Value,
        source: &Value,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        // stream.js:435-439.
        if item.is_null() || nr_jsw::is_undefined(&item) {
            return Ok(());
        }
        let valuable = utils_stream_helpers::has_valuable_content(item.clone(), source.clone())?;
        if !nr_jsw::truthy(&valuable) {
            return Ok(());
        }
        // stream.js:442-451.
        let finish = get(&first(&get(&item, "choices")), "finish_reason");
        let is_finish_chunk = is(&get(&item, "type"), "message_delta") || nr_jsw::truthy(&finish);
        let finish_reason = nr_jsw::truthy(&get(&self.state, "finishReason"));
        let item_usage_valid = has_valid_usage(&get(&item, "usage"));
        if finish_reason && is_finish_chunk && !item_usage_valid && self.total_content_length > 0.0
        {
            let length = self.total_content_length;
            let estimated = estimate_usage(&self.options.body, length, source);
            nr_jsw::set(
                &mut item,
                "usage",
                filter_usage_for_format(&estimated, source),
            );
            nr_jsw::set(&mut self.state, "usage", estimated);
        } else if finish_reason && is_finish_chunk && nr_jsw::truthy(&get(&self.state, "usage")) {
            let buffered = add_buffer_to_usage(&get(&self.state, "usage"));
            nr_jsw::set(
                &mut item,
                "usage",
                filter_usage_for_format(&buffered, source),
            );
        }
        // stream.js:459-463, computed on the same item before `format_sse` consumes it; the
        // callback still fires after the enqueue below, matching the source order.
        let data = get(&item, "data");
        let data_or_item = if nr_jsw::is_undefined(&data) || data.is_null() {
            item.clone()
        } else {
            data
        };
        let responses_terminal = is(source, formats::OPENAI_RESPONSES)
            && nr_jsw::truthy(
                &utils_responses_stream_helpers::is_open_ai_responses_terminal_event(
                    get(&item, "event"),
                    data_or_item,
                )?,
            );
        let is_terminal_item = is(&get(&item, "type"), "message_stop") || responses_terminal;
        // stream.js:453-456.
        let output = format_sse(item, source)?;
        io.log("appendConvertedChunk", &output);
        out.push(output);
        self.sse_emitted_count += 1;
        if is_terminal_item {
            io.terminal();
        }
        Ok(())
    }

    /// The `setTimeout` callback of stream.js:465-469, run when timer `id` fires.
    pub fn on_timer(&mut self, id: u64, io: &mut SseIo<'_>, out: &mut Vec<String>) {
        if self.completion_flush_timer != Some(id) {
            return;
        }
        self.completion_flush_timer = None;
        if nr_jsw::truthy(&get(&self.state, "completedSent")) {
            return;
        }
        // `try { flushPendingCompletion(controller) } catch { /* controller already closed */ }`.
        let _ = self.flush_pending_completion(io, out);
    }

    /// `flush(controller)` (stream.js:474-589).
    pub fn flush(&mut self, io: &mut SseIo<'_>, out: &mut Vec<String>) {
        // stream.js:475-477.
        let summary = js_entry_order(&self.event_type_counts)
            .iter()
            .map(|(key, count)| format!("{key}={count}"))
            .collect::<Vec<_>>()
            .join(",");
        let summary = if summary.is_empty() {
            "none".to_owned()
        } else {
            summary
        };
        let message = format!(
            "flush | provider={} | model={} | recvLines={} | emitted={} | events=[{summary}]",
            nr_jsw::js_to_string(&self.options.provider),
            nr_jsw::js_to_string(&self.options.model),
            self.sse_line_count,
            self.sse_emitted_count,
        );
        (io.dbg)("SSE", &message);
        // stream.js:474-589 has no `trackPendingRequest`: the pending flag is cleared by
        // chatCore.js:439/515/566 (`pending?.finish()`), never inside the stream.
        // stream.js:478 and 585-588.
        if let Err(error) = self.flush_body(io, out) {
            println!("Error in flush: {error}");
            self.finalize_stream(io);
        }
    }

    /// The `try` block of `flush` (stream.js:479-584).
    fn flush_body(&mut self, io: &mut SseIo<'_>, out: &mut Vec<String>) -> Result<(), String> {
        // stream.js:479-480.
        let remaining = self.decoder.decode(&[], false);
        if !remaining.is_empty() {
            self.buffer.push_str(&remaining);
        }
        // stream.js:482-511.
        if self.is_passthrough() {
            let tail = nr_jsw::trim(&self.buffer).to_owned();
            let tail_is_done = is_done_line(&tail);
            if !tail_is_done && !self.buffer.is_empty() {
                let output = match self.buffer.strip_prefix("data:") {
                    Some(rest) if !self.buffer.starts_with("data: ") => format!("data: {rest}"),
                    _ => self.buffer.clone(),
                };
                io.log("appendConvertedChunk", &output);
                out.push(output);
            }
            let provider = &self.options.provider;
            let is_gemini_family =
                is(provider, "antigravity") || is(provider, "gemini") || is(provider, "vertex");
            if !self.stream_done_sent && !is_gemini_family {
                let done = "data: [DONE]\n\n".to_owned();
                io.log("appendConvertedChunk", &done);
                out.push(done);
            }
            self.finalize_stream(io);
            return Ok(());
        }
        let target = self.options.target_format.clone();
        let source = self.options.source_format.clone();
        // stream.js:513-547.
        let tail = nr_jsw::trim(&self.buffer).to_owned();
        if !tail.is_empty() {
            let mut stdout = String::new();
            let line = json!(tail);
            let parsed = utils_stream_helpers::parse_sse_line(line, target.clone(), &mut stdout);
            print!("{stdout}");
            let parsed = parsed?;
            let done = nr_jsw::truthy(&get(&parsed, "done"));
            let is_done_sentinel = done && !is(&target, formats::OLLAMA);
            if nr_jsw::truthy(&parsed) && !is_done_sentinel {
                let extracted = extract_usage(&parsed);
                if nr_jsw::truthy(&extracted) {
                    let merged = merge_usage(&get(&self.state, "usage"), &extracted);
                    nr_jsw::set(&mut self.state, "usage", merged);
                }
                let translated = translator_index::translate_response(
                    target.clone(),
                    source.clone(),
                    parsed,
                    &mut self.state,
                )?;
                Self::emit_flushed_items(translated, &source, io, out)?;
            }
        }
        // stream.js:549-565.
        let flushed = translator_index::translate_response(
            target.clone(),
            source.clone(),
            Value::Null,
            &mut self.state,
        )?;
        Self::emit_flushed_items(flushed, &source, io, out)?;
        // stream.js:568-574.
        let keeps_responses_format =
            is(&target, formats::OPENAI_RESPONSES) && is(&source, formats::OPENAI_RESPONSES);
        if keeps_responses_format && !self.open_ai_responses_terminal_seen {
            let failed = Self::incomplete_responses_failure(io)?;
            io.log("appendConvertedChunk", &failed);
            out.push(failed);
            self.open_ai_responses_terminal_seen = true;
        }
        // stream.js:576-582.
        if keeps_responses_format && !self.open_ai_responses_done_sent && !self.stream_done_sent {
            let done = "data: [DONE]\n\n".to_owned();
            io.log("appendConvertedChunk", &done);
            out.push(done);
            self.open_ai_responses_done_sent = true;
            self.stream_done_sent = true;
        }
        // stream.js:584.
        self.finalize_stream(io);
        Ok(())
    }

    /// The flush-time item loops (stream.js:538-545 and 558-565): unlike the transform loop
    /// they neither filter empty items nor inject usage. `_openaiIntermediate`
    /// (stream.js:531-536, 551-556) is not ported, as in `translate_line`.
    fn emit_flushed_items(
        translated: Value,
        source: &Value,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if let Value::Array(items) = translated {
            for item in items {
                if item.is_null() || nr_jsw::is_undefined(&item) {
                    continue;
                }
                let output = format_sse(item, source)?;
                io.log("appendConvertedChunk", &output);
                out.push(output);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_keeps_a_split_sequence_and_replaces_a_dangling_one() {
        let mut decoder = StreamDecoder::default();
        let bytes = "é😀".as_bytes();
        assert_eq!(decoder.decode(&bytes[..1], true), "");
        assert_eq!(decoder.decode(&bytes[1..4], true), "é");
        assert_eq!(decoder.decode(&bytes[4..], true), "😀");
        assert_eq!(decoder.decode(&bytes[..1], true), "");
        assert_eq!(decoder.decode(&[], false), "\u{FFFD}");
    }

    #[test]
    fn decoder_replaces_invalid_bytes_and_drops_one_leading_bom() {
        let mut decoder = StreamDecoder::default();
        assert_eq!(decoder.decode(b"\xEF\xBB\xBFa\xFFb", true), "a\u{FFFD}b");
        assert_eq!(decoder.decode("\u{FEFF}c".as_bytes(), true), "\u{FEFF}c");
    }

    #[test]
    fn entries_put_array_index_keys_first() {
        let entries = vec![
            ("b".to_owned(), 1),
            ("2".to_owned(), 1),
            ("01".to_owned(), 1),
        ];
        let keys: Vec<_> = js_entry_order(&entries).into_iter().map(|e| e.0).collect();
        assert_eq!(keys, ["2", "b", "01"]);
    }
}
