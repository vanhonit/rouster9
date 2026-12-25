//! Port of `parseStream` and `buildSseResponse` of `codex.js` — the Codex SSE event stream,
//! collected or piped to the client, with the streaming UTF-8 decoder of `response.body`.

use std::collections::VecDeque;
use std::sync::Arc;

use futures_util::StreamExt;
use nr_jsw::{
    for_of_value, is_undefined, number, parse, props, stringify, to_string, trim, truthy,
};
use serde_json::{Map, Value, json};

use super::codex::{ImageUsage, NO_IMAGE_MESSAGE, extract_stream_error, image_result, now_sec};
use crate::net::{Account, ByteStream, Net};
use crate::outcome::{MediaResponse, Payload};

/// The `Error` the source throws mid-stream: a message plus the optional error fields.
pub(crate) struct StreamThrown {
    pub message: String,
    pub code: Option<String>,
    pub kind: Option<String>,
    pub param: Option<String>,
}

/// A streaming UTF-8 decoder: `new TextDecoder().decode(value, { stream: true })`.
pub(crate) struct Utf8Stream {
    pending: Vec<u8>,
    strip_bom: bool,
}

impl Utf8Stream {
    pub(crate) fn new() -> Self {
        Self {
            pending: Vec::new(),
            strip_bom: true,
        }
    }

    /// Decode one chunk; an unfinished tail is kept for the next push and never flushed.
    pub(crate) fn push(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        // Everything but a character that the next chunk may still complete.
        let unfinished = match self.pending.utf8_chunks().last() {
            Some(last) => match std::str::from_utf8(last.invalid()) {
                Err(error) if error.error_len().is_none() => last.invalid().len(),
                _ => 0,
            },
            None => 0,
        };
        let tail = self.pending.split_off(self.pending.len() - unfinished);
        let ready = std::mem::replace(&mut self.pending, tail);
        let out = String::from_utf8_lossy(&ready).into_owned();
        if self.strip_bom {
            if let Some(rest) = out.strip_prefix('\u{FEFF}') {
                self.strip_bom = false;
                return rest.to_owned();
            }
            if !out.is_empty() {
                self.strip_bom = false;
            }
        }
        out
    }
}

/// `text.slice(0, 300)` — by UTF-16 code units, as the source counts them.
pub(crate) fn js_slice_utf16(text: &str, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = end.min(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The parser state shared by the collected and the client paths.
pub(crate) struct SseParser {
    has_client: bool,
    decoder: Utf8Stream,
    buffer: String,
    pub(crate) image_b64: Option<Value>,
    pub(crate) upstream_error: Option<String>,
    assistant_text: String,
    last_event: Option<String>,
    bytes_received: u64,
    last_progress_ms: f64,
    pub(crate) usage: Option<ImageUsage>,
    pub(crate) out: VecDeque<Vec<u8>>,
}

impl SseParser {
    pub(crate) fn new(has_client: bool) -> Self {
        Self {
            has_client,
            decoder: Utf8Stream::new(),
            buffer: String::new(),
            image_b64: None,
            upstream_error: None,
            assistant_text: String::new(),
            last_event: None,
            bytes_received: 0,
            last_progress_ms: 0.0,
            usage: None,
            out: VecDeque::new(),
        }
    }

    /// One read of `reader.read()`: count the raw bytes, decode, split on two LF.
    pub(crate) fn push_chunk(&mut self, chunk: &[u8], net: &impl Net) -> Result<(), StreamThrown> {
        self.bytes_received += chunk.len() as u64;
        let decoded = self.decoder.push(chunk);
        self.buffer.push_str(&decoded);
        while let Some(index) = self.buffer.find("\n\n") {
            let block = self.buffer[..index].to_owned();
            self.buffer.replace_range(..index + 2, "");
            self.process_block(&block, net)?;
        }
        Ok(())
    }

    /// One event block of the source loop.
    fn process_block(&mut self, block: &str, net: &impl Net) -> Result<(), StreamThrown> {
        let mut event_name: Option<String> = None;
        let mut data_str = String::new();
        for line in block.split('\n') {
            if let Some(rest) = line.strip_prefix("event:") {
                event_name = Some(trim(rest).to_owned());
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_str.push_str(trim(rest));
            }
        }
        let Some(event_name) = event_name else {
            return Ok(());
        };
        if self.last_event.as_deref() != Some(event_name.as_str()) {
            self.last_event = Some(event_name.clone());
        }
        let now = net.now_ms();
        if self.has_client && now - self.last_progress_ms > 200.0 {
            self.last_progress_ms = now;
            let info = json!({ "stage": event_name, "bytesReceived": self.bytes_received });
            self.emit("progress", &info);
        }
        if (event_name == "error" || event_name == "response.failed") && !data_str.is_empty() {
            return Err(self.upstream_failure(&event_name, &data_str));
        }
        // Empty data does not parse, so the source's `&& dataStr` needs no check of its own.
        if event_name == "response.image_generation_call.partial_image"
            && let Some(data) = parse(&data_str)
        {
            let b64 = props::opt(&data, "partial_image_b64");
            if self.has_client && truthy(&b64) {
                let index = props::opt(&data, "partial_image_index");
                self.emit("partial_image", &json!({ "b64_json": b64, "index": index }));
            }
        }
        if event_name == "response.output_text.delta"
            && let Some(data) = parse(&data_str)
        {
            let delta = props::opt(&data, "delta");
            if truthy(&delta) {
                self.assistant_text.push_str(&to_string(&delta));
            }
        }
        if event_name == "response.output_item.done" && !data_str.is_empty() {
            self.output_item_done(&data_str);
        }
        if (event_name == "response.completed" || event_name == "response.done")
            && !data_str.is_empty()
        {
            self.completed(&data_str);
        }
        Ok(())
    }

    /// The `error` / `response.failed` event: the `Error` the source throws.
    fn upstream_failure(&self, event_name: &str, data_str: &str) -> StreamThrown {
        let failed = format!("Codex upstream failed ({event_name})");
        let Some(data) = parse(data_str) else {
            return StreamThrown {
                message: failed,
                code: None,
                kind: None,
                param: None,
            };
        };
        let error = {
            let direct = props::opt(&data, "error");
            if truthy(&direct) {
                direct
            } else {
                let nested = props::opt(&props::opt(&data, "response"), "error");
                if truthy(&nested) { nested } else { data }
            }
        };
        let raw_message = props::opt(&error, "message");
        let message = if truthy(&raw_message) {
            to_string(&raw_message)
        } else {
            failed
        };
        let mut thrown = StreamThrown {
            message,
            code: None,
            kind: None,
            param: None,
        };
        if let Value::String(text) = props::opt(&error, "code") {
            thrown.code = Some(text);
        }
        if let Value::String(text) = props::opt(&error, "type") {
            thrown.kind = Some(text);
        }
        if let Value::String(text) = props::opt(&error, "param") {
            thrown.param = Some(text);
        }
        thrown
    }

    /// The `response.output_item.done` event: the image result or an item error, or a
    /// text message.
    fn output_item_done(&mut self, data_str: &str) {
        let Some(data) = parse(data_str) else {
            return;
        };
        let item = props::opt(&data, "item");
        let item_type = props::opt(&item, "type");
        if item_type == json!("image_generation_call") {
            let result = props::opt(&item, "result");
            if truthy(&result) {
                self.image_b64 = Some(result);
            } else if let Some(message) = extract_stream_error(&item) {
                self.upstream_error = Some(message);
            }
        } else if item_type == json!("message")
            && let Some(text) = Self::message_text(&item)
        {
            self.assistant_text = text;
        }
    }

    /// `item.content?.map(...).filter(Boolean).join(" ")`; a content without a `map`
    /// throws inside the event try and keeps the old text.
    fn message_text(item: &Value) -> Option<String> {
        let content = props::opt(item, "content");
        if content.is_null() || is_undefined(&content) {
            return None;
        }
        let Value::Array(parts) = &content else {
            return None;
        };
        let picked: Vec<String> = parts
            .iter()
            .filter_map(|part| {
                if let Value::String(text) = part {
                    return Some(text.clone());
                }
                let text = props::opt(part, "text");
                let chosen = if truthy(&text) {
                    text
                } else {
                    props::opt(part, "output_text")
                };
                if truthy(&chosen) {
                    Some(to_string(&chosen))
                } else {
                    None
                }
            })
            .collect();
        let joined = picked.join(" ");
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    }

    /// The `response.completed` event: the usage and the `output` items.
    fn completed(&mut self, data_str: &str) {
        let Some(data) = parse(data_str) else {
            return;
        };
        let response = props::opt(&data, "response");
        let mut usage_raw = props::opt(&response, "usage");
        if usage_raw.is_null() || is_undefined(&usage_raw) {
            usage_raw = props::opt(&data, "usage");
        }
        if let Some(found) = super::codex::read_image_usage(&usage_raw) {
            self.usage = Some(found);
        }
        let response_output = props::opt(&response, "output");
        let output = if truthy(&response_output) {
            response_output
        } else {
            let top = props::opt(&data, "output");
            if truthy(&top) { top } else { json!([]) }
        };
        let items = match for_of_value(&output) {
            Ok(items) => items,
            Err(_) => return,
        };
        for item in items {
            let item_type = props::opt(&item, "type");
            if item_type == json!("image_generation_call") {
                let result = props::opt(&item, "result");
                if truthy(&result) {
                    self.image_b64 = Some(result);
                }
            }
        }
    }

    /// The tail after the upstream ends: a text-only answer becomes the upstream error.
    pub(crate) fn finish(&mut self) {
        if self.image_b64.is_none()
            && self.upstream_error.is_none()
            && !self.assistant_text.is_empty()
        {
            let quoted = js_slice_utf16(trim(&self.assistant_text), 300);
            self.upstream_error = Some(format!(
                "Codex returned text instead of an image: \"{quoted}\""
            ));
        }
    }

    /// One client event, `event: <name>\ndata: <json>\n\n`.
    fn emit(&mut self, event: &str, data: &Value) {
        let text = format!("event: {event}\ndata: {}\n\n", stringify(data));
        self.out.push_back(text.into_bytes());
    }
}

/// What `parseStream` returns: the image, the usage, or why there is no image.
pub(crate) struct Collected {
    pub upstream_error: Option<String>,
    pub image_b64: Option<Value>,
    pub usage: Option<ImageUsage>,
}

/// `parseStream(response, log)` — everything read to the end.
pub(crate) async fn collect(
    upstream: ByteStream,
    net: &impl Net,
) -> Result<Collected, StreamThrown> {
    let mut body = upstream;
    let mut parser = SseParser::new(false);
    while let Some(chunk) = body.next().await {
        match chunk {
            Ok(chunk) => parser.push_chunk(&chunk, net)?,
            Err(error) => {
                return Err(StreamThrown {
                    message: error.message,
                    code: None,
                    kind: None,
                    param: None,
                });
            }
        }
    }
    parser.finish();
    Ok(Collected {
        upstream_error: parser.upstream_error,
        image_b64: parser.image_b64,
        usage: parser.usage,
    })
}

struct ClientState<N: Net, A: Account> {
    parser: SseParser,
    upstream: ByteStream,
    upstream_done: bool,
    finished: bool,
    net: Arc<N>,
    account: Arc<A>,
}

impl<N: Net, A: Account> ClientState<N, A> {
    /// The tail of `buildSseResponse`: the `done` event with the image, or the error event.
    async fn finalize(&mut self) {
        let b64 = self.parser.image_b64.take().filter(truthy);
        match b64 {
            Some(b64) => {
                if let Some(usage) = &self.parser.usage {
                    self.account.used(&usage.tokens).await;
                }
                self.account.succeeded().await;
                let created = number(now_sec(&*self.net));
                let result = image_result(
                    created,
                    json!([{ "b64_json": b64 }]),
                    self.parser.usage.as_ref(),
                );
                self.parser.emit("done", &result);
            }
            None => {
                let message = self
                    .parser
                    .upstream_error
                    .clone()
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| NO_IMAGE_MESSAGE.to_owned());
                self.parser
                    .out
                    .push_back(error_event_bytes(&json!({ "message": message })));
            }
        }
    }
}

/// The `event: error` payload of a thrown stream error: message plus the set fields.
fn thrown_event(thrown: &StreamThrown) -> Value {
    let mut event = Map::new();
    let message = if thrown.message.is_empty() {
        "Stream failed".to_owned()
    } else {
        thrown.message.clone()
    };
    event.insert("message".to_owned(), json!(message));
    if let Some(code) = thrown.code.clone().filter(|text| !text.is_empty()) {
        event.insert("code".to_owned(), json!(code));
    }
    if let Some(kind) = thrown.kind.clone().filter(|text| !text.is_empty()) {
        event.insert("type".to_owned(), json!(kind));
    }
    if let Some(param) = thrown.param.clone().filter(|text| !text.is_empty()) {
        event.insert("param".to_owned(), json!(param));
    }
    Value::Object(event)
}

/// The bytes of an `event: error` block.
fn error_event_bytes(data: &Value) -> Vec<u8> {
    format!("event: error\ndata: {}\n\n", stringify(data)).into_bytes()
}

/// `buildSseResponse` — the client's SSE response; the upstream is read lazily as the
/// client pulls, never collected first.
pub(crate) fn client_response<N, A>(
    upstream: ByteStream,
    net: Arc<N>,
    account: Arc<A>,
) -> MediaResponse
where
    N: Net + Send + 'static,
    A: Account + Send + 'static,
{
    let state = ClientState {
        parser: SseParser::new(true),
        upstream,
        upstream_done: false,
        finished: false,
        net,
        account,
    };
    let stream = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(event) = state.parser.out.pop_front() {
                return Some((Ok(event), state));
            }
            if state.finished {
                return None;
            }
            if !state.upstream_done {
                match state.upstream.next().await {
                    Some(Ok(chunk)) => {
                        if let Err(thrown) = state.parser.push_chunk(&chunk, &*state.net) {
                            state
                                .parser
                                .out
                                .push_back(error_event_bytes(&thrown_event(&thrown)));
                            state.finished = true;
                        }
                    }
                    Some(Err(error)) => {
                        let message = if error.message.is_empty() {
                            "Stream failed".to_owned()
                        } else {
                            error.message
                        };
                        state
                            .parser
                            .out
                            .push_back(error_event_bytes(&json!({ "message": message })));
                        state.finished = true;
                    }
                    None => {
                        state.upstream_done = true;
                        state.parser.finish();
                        state.finalize().await;
                        state.finished = true;
                    }
                }
                continue;
            }
            state.finished = true;
        }
    });
    MediaResponse {
        status: 200,
        headers: vec![
            ("access-control-allow-origin".to_owned(), "*".to_owned()),
            (
                "cache-control".to_owned(),
                "no-cache, no-transform".to_owned(),
            ),
            ("connection".to_owned(), "keep-alive".to_owned()),
            ("content-type".to_owned(), "text/event-stream".to_owned()),
            ("x-accel-buffering".to_owned(), "no".to_owned()),
        ],
        body: Payload::Stream(Box::pin(stream)),
    }
}

#[cfg(test)]
mod tests;
