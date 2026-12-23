//! codex.js after the upstream call: the start of the answer is held until it carries output, so an
//! overload inside a 200 stream can still fail over (`_peekSseTransientError` and its helpers).

use futures_util::future::{Either, select};
use futures_util::stream::{self, Fuse};
use futures_util::{Stream, StreamExt as _};
use nr_jsw::props::opt;
use nr_jsw::{to_string, trim, truthy};
use nr_xlate_shared::config_runtime_config::env_ms;
use serde_json::Value;

use crate::error::ExecError;
use crate::hooks::Hooks;
use crate::transport::{BodyStream, UpstreamResponse};

const RETRY_PATTERNS: [&str; 2] = ["server_is_overloaded", "service_unavailable_error"];
const ACCOUNT_FALLBACK_PATTERNS: [&str; 2] = ["selected model is at capacity", "model_at_capacity"];
/// Events that carry no generated output.
const HANDSHAKE_EVENTS: [&str; 5] = [
    "response.created",
    "response.in_progress",
    "response.metadata",
    "codex.rate_limits",
    "codex.response.metadata",
];
const HEARTBEAT_EVENT: &str = "keepalive";
const MAX_HANDSHAKES: usize = 16;
/// Heartbeats of a queued request count only against this time.
const MAX_WAIT_MS: f64 = 4.0 * 60.0 * 1000.0;
const USER_OUTPUT_PATTERNS: [&str; 4] = [
    "event: response.output_text.delta",
    "event: response.function_call_arguments.delta",
    "\"type\":\"response.output_text.delta\"",
    "\"type\":\"response.function_call_arguments.delta\"",
];
/// Compared with the decoded text's length in UTF-16 units.
const PEEK_LENGTH: usize = 256 * 1024;
const CAPACITY_MESSAGE: &str = "Selected model is at capacity. Please try a different model.";
const MAX_MESSAGE_DEPTH: usize = 6;
const JSON_IDLE_TIMEOUT_ENV: &str = "RESPONSES_JSON_IDLE_TIMEOUT_MS";
const JSON_IDLE_TIMEOUT_MS: f64 = 120.0 * 1000.0;

/// What `_peekSseTransientError` found at the start of an answer.
pub enum Peek {
    /// Nothing to act on: the response, with the bytes already read put back in front.
    Commit(UpstreamResponse),
    /// An overload before any output. The upstream body is dropped (`reader.cancel()`).
    Overload(Overload),
    /// A JSON client's read stalled for `RESPONSES_JSON_IDLE_TIMEOUT_MS`.
    IdleTimeout,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Overload {
    /// The pattern or error code that matched.
    pub matched: String,
    /// The upstream's own message, or `matched`.
    pub message: String,
    /// The model is at capacity for this account: never retried on it.
    pub account_fallback: bool,
    /// Seen in an SSE frame before any output.
    pub startup: bool,
}

impl Overload {
    fn new(matched: String, text: &str, startup: bool) -> Self {
        Self {
            message: error_message(text, &matched),
            account_fallback: ACCOUNT_FALLBACK_PATTERNS.contains(&matched.as_str()),
            matched,
            startup,
        }
    }
}

/// The streaming `TextDecoder`: an unfinished character waits for the next chunk.
#[derive(Default)]
struct Decoder {
    pending: Vec<u8>,
    past_bom: bool,
}

impl Decoder {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = self.pending.as_slice();
        while let Err(error) = std::str::from_utf8(rest) {
            let (valid, after) = rest.split_at(error.valid_up_to());
            text.push_str(&String::from_utf8_lossy(valid));
            rest = after;
            let Some(width) = error.error_len() else {
                break;
            };
            text.push(char::REPLACEMENT_CHARACTER);
            rest = &rest[width..];
        }
        if let Ok(valid) = std::str::from_utf8(rest) {
            text.push_str(valid);
            rest = &[];
        }
        self.pending = rest.to_vec();
        if !self.past_bom && !text.is_empty() {
            self.past_bom = true;
            if text.starts_with('\u{feff}') {
                text.remove(0);
            }
        }
        text
    }

    /// `decoder.decode()`: an unfinished character ends as one replacement character.
    fn finish(&mut self) -> String {
        if std::mem::take(&mut self.pending).is_empty() {
            return String::new();
        }
        char::REPLACEMENT_CHARACTER.to_string()
    }
}

/// `typeof value === "string" && value.trim()`
fn filled(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (!trim(text).is_empty()).then(|| text.to_owned())
}

/// `findNestedMessage(value, depth)` (codex.js:176-195).
fn nested_message(value: &Value, depth: usize) -> Option<String> {
    if depth > MAX_MESSAGE_DEPTH {
        return None;
    }
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .find_map(|item| nested_message(item, depth + 1));
    }
    value.as_object()?;
    let error = opt(value, "error");
    let failed = opt(&opt(value, "response"), "error");
    [value, &error, &failed]
        .into_iter()
        .find_map(|holder| filled(&opt(holder, "message")))
        .or_else(|| {
            nr_jsw::entries(value)
                .iter()
                .find_map(|(_, child)| nested_message(child, depth + 1))
        })
}

/// `extractSseErrorMessage(text, fallback)` (codex.js:197-214).
fn error_message(text: &str, fallback: &str) -> String {
    let wanted = CAPACITY_MESSAGE.to_ascii_lowercase();
    if let Some(start) = text.to_ascii_lowercase().find(&wanted) {
        return text[start..start + wanted.len()].to_owned();
    }
    text.split('\n')
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| nr_jsw::parse(trim(data)))
        .find_map(|data| nested_message(&data, 0))
        .unwrap_or_else(|| fallback.to_owned())
}

/// `splitSseFrames(state, decoded)` (codex.js:218-225). A trailing CR waits: it may be half of a
/// CRLF pair.
fn split_frames(pending: &mut String, decoded: &str) -> Vec<String> {
    pending.push_str(decoded);
    let held = pending.strip_suffix('\r');
    let body = held.unwrap_or(pending);
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    let tail = if held.is_some() { "\r" } else { "" };
    let mut frames: Vec<String> = body.split("\n\n").map(str::to_owned).collect();
    *pending = frames.pop().unwrap_or_default() + tail;
    frames
}

/// `extractCodexBootstrapErrorBody(payload, eventType)` (codex.js:227-231).
fn error_body(payload: &Value, event: &str) -> Option<Value> {
    let own = opt(payload, "error");
    if event == "response.failed" {
        let nested = opt(&opt(payload, "response"), "error");
        return [nested, own].into_iter().find(truthy);
    }
    if truthy(&own) {
        return Some(own);
    }
    (opt(payload, "type") == "error").then(|| payload.clone())
}

/// `codexOverloadPattern(errorBody)` (codex.js:234-248): `None` for an error of the request.
fn overload_pattern(body: &Value) -> Option<String> {
    let field = |key: &str| {
        let value = opt(body, key);
        truthy(&value).then(|| to_string(&value).to_lowercase())
    };
    let (kind, code) = (field("type"), field("code"));
    let text = match body.as_str() {
        Some(text) => text.to_lowercase(),
        None => {
            let parts = [kind.clone(), code.clone(), field("message")];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
        }
    };
    let is = |value: &Option<String>, name: &str| value.as_deref() == Some(name);
    if is(&kind, "service_unavailable_error")
        || is(&code, "server_is_overloaded")
        || is(&kind, "rate_limit_error")
        || is(&code, "rate_limit_exceeded")
    {
        return code.or(kind);
    }
    find_pattern(&ACCOUNT_FALLBACK_PATTERNS, &text).or_else(|| find_pattern(&RETRY_PATTERNS, &text))
}

fn find_pattern(patterns: &[&str], text: &str) -> Option<String> {
    let found = patterns.iter().find(|pattern| text.contains(**pattern))?;
    Some((*found).to_owned())
}

#[derive(Debug, PartialEq, Eq)]
enum Frame {
    /// A comment or a queue heartbeat.
    Idle,
    Handshake,
    Overload(String),
    /// A failure that another account would not change: the client gets it in the stream.
    Terminal,
    Output,
}

/// `classifyCodexBootstrapFrame(frame)` (codex.js:253-276).
fn classify(frame: &str) -> Frame {
    // A line break inside the data is JSON whitespace, so the spaces `trimStart` drops do not
    // change what is parsed.
    let data: Vec<&str> = frame
        .split('\n')
        .filter_map(|line| line.strip_prefix("data:"))
        .map(trim)
        .collect();
    let data = data.join("\n");
    if trim(&data).is_empty() {
        return Frame::Idle;
    }
    let Some(payload) = nr_jsw::parse(trim(&data)) else {
        return Frame::Output;
    };
    let named = frame
        .split('\n')
        .find_map(|line| line.strip_prefix("event:"))
        .map(trim)
        .filter(|name| !name.is_empty());
    let kind = opt(&payload, "type");
    let event = named.or(kind.as_str()).unwrap_or("");
    let error = error_body(&payload, event);
    if error.is_some() || event == "error" || event == "response.failed" {
        let matched = error.as_ref().and_then(overload_pattern);
        return matched.map_or(Frame::Terminal, Frame::Overload);
    }
    if event == HEARTBEAT_EVENT {
        return Frame::Idle;
    }
    if HANDSHAKE_EVENTS.contains(&event) {
        return Frame::Handshake;
    }
    Frame::Output
}

enum Step {
    Hold,
    Release,
    Overload(Overload),
}

/// The SSE side of the peek: which frames were seen and since when.
struct Bootstrap {
    pending: String,
    handshakes: usize,
    started_at: f64,
}

impl Bootstrap {
    /// codex.js:462-491
    fn read(&mut self, decoded: &str, hooks: &mut dyn Hooks) -> Step {
        for frame in split_frames(&mut self.pending, decoded) {
            if trim(&frame).is_empty() {
                continue;
            }
            match classify(&frame) {
                Frame::Overload(matched) => {
                    return Step::Overload(Overload::new(matched, &frame, true));
                }
                Frame::Terminal | Frame::Output => return Step::Release,
                Frame::Handshake => {
                    self.handshakes += 1;
                    if self.handshakes > MAX_HANDSHAKES {
                        return Step::Release;
                    }
                }
                Frame::Idle => {}
            }
            if hooks.now_ms() - self.started_at > MAX_WAIT_MS {
                return Step::Release;
            }
        }
        Step::Hold
    }

    /// The end of the stream: what is left is one last frame, and only an overload matters.
    fn finish(&self, tail: &str) -> Option<Overload> {
        let frame = format!("{}{tail}", self.pending);
        match classify(&frame) {
            Frame::Overload(matched) => Some(Overload::new(matched, &frame, true)),
            _ => None,
        }
    }
}

/// codex.js:493-499: a JSON body, searched as text.
fn scan_json(text: &str) -> Step {
    let lower = text.to_lowercase();
    let matched = find_pattern(&ACCOUNT_FALLBACK_PATTERNS, &lower)
        .or_else(|| find_pattern(&RETRY_PATTERNS, &lower));
    if let Some(matched) = matched {
        return Step::Overload(Overload::new(matched, text, false));
    }
    if USER_OUTPUT_PATTERNS.iter().any(|p| lower.contains(p)) {
        return Step::Release;
    }
    Step::Hold
}

type Chunk = Option<Result<Vec<u8>, ExecError>>;

/// `readResponsesJsonChunk(reader)` (utils/responsesJsonIdleTimeout.js): `Err` when it stalls.
async fn read_with_deadline<S>(body: &mut S, hooks: &mut dyn Hooks) -> Result<Chunk, ()>
where
    S: Stream<Item = Result<Vec<u8>, ExecError>> + Unpin,
{
    let raw = std::env::var(JSON_IDLE_TIMEOUT_ENV).ok();
    let (fire, stalled) = tokio::sync::oneshot::channel();
    let timer = hooks.set_timer(
        env_ms(raw.as_deref(), JSON_IDLE_TIMEOUT_MS),
        Box::new(move || {
            let _ = fire.send(());
        }),
    );
    let result = match select(body.next(), stalled).await {
        Either::Left((chunk, _)) => Ok(chunk),
        Either::Right(_) => Err(()),
    };
    hooks.clear_timer(timer);
    result
}

/// `_peekSseTransientError(response, buffersJson)` (codex.js:424-529).
pub async fn peek(
    mut response: UpstreamResponse,
    buffers_json: bool,
    hooks: &mut dyn Hooks,
) -> Peek {
    if !response.ok() || matches!(response.status, 204 | 205) {
        return Peek::Commit(response);
    }
    let kind = response.header("content-type").unwrap_or("");
    let is_sse = kind.is_empty() || kind.contains("text/event-stream");
    let empty: BodyStream = Box::pin(stream::empty());
    // Fused: a body that has ended is asked again when the held chunks are used up.
    let mut body: Fuse<BodyStream> = std::mem::replace(&mut response.body, empty).fuse();
    let mut held: Vec<Result<Vec<u8>, ExecError>> = Vec::new();
    let mut decoder = Decoder::default();
    let mut text = String::new();
    let mut length = 0;
    let mut bootstrap = Bootstrap {
        pending: String::new(),
        handshakes: 0,
        started_at: hooks.now_ms(),
    };
    while length < PEEK_LENGTH {
        let chunk = if is_sse && buffers_json {
            match read_with_deadline(&mut body, hooks).await {
                Ok(chunk) => chunk,
                Err(()) => return Peek::IdleTimeout,
            }
        } else {
            body.next().await
        };
        let bytes = match chunk {
            Some(Ok(bytes)) => bytes,
            Some(Err(error)) => {
                // The client meets the same error after the chunks that came before it.
                hooks.dbg("CODEX", &format!("peek read error: {}", error.message));
                held.push(Err(error));
                break;
            }
            None => {
                let tail = decoder.finish();
                match is_sse.then(|| bootstrap.finish(&tail)).flatten() {
                    Some(overload) => return Peek::Overload(overload),
                    None => break,
                }
            }
        };
        let decoded = decoder.decode(&bytes);
        held.push(Ok(bytes));
        length += decoded.encode_utf16().count();
        let step = if is_sse {
            bootstrap.read(&decoded, hooks)
        } else {
            text.push_str(&decoded);
            scan_json(&text)
        };
        match step {
            Step::Hold => {}
            Step::Release => break,
            Step::Overload(overload) => return Peek::Overload(overload),
        }
    }
    response.body = Box::pin(stream::iter(held).chain(body));
    Peek::Commit(response)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_character_cut_between_chunks_is_decoded_once() {
        let bytes = "\u{feff}a😀".as_bytes();
        let mut decoder = Decoder::default();
        let text: String = bytes.iter().map(|b| decoder.decode(&[*b])).collect();
        assert_eq!(text, "a😀");
        assert_eq!(decoder.finish(), "");
        assert_eq!(decoder.decode(b"x\xffy\xf0\x9f"), "x\u{fffd}y");
        assert_eq!(decoder.finish(), "\u{fffd}");
    }

    #[test]
    fn a_crlf_pair_cut_between_chunks_is_one_line_break() {
        let mut pending = String::new();
        assert!(split_frames(&mut pending, "event: x\r").is_empty());
        assert!(split_frames(&mut pending, "\ndata: 1\r\n\r").is_empty());
        assert_eq!(split_frames(&mut pending, "\n"), ["event: x\ndata: 1"]);
    }

    #[test]
    fn a_failure_of_the_request_is_terminal() {
        let failed = json!({"response": {"error": {"code": "context_length_exceeded"}}});
        let frame = format!("event: response.failed\ndata: {failed}");
        assert_eq!(classify(&frame), Frame::Terminal);
    }

    #[test]
    fn a_string_error_is_searched_as_text() {
        let found = overload_pattern(&json!("Model_At_Capacity now"));
        assert_eq!(found.as_deref(), Some("model_at_capacity"));
        assert_eq!(overload_pattern(&json!("bad input")), None);
    }

    #[test]
    fn a_message_is_never_a_bare_string() {
        let payload = json!({"note": "text", "inner": [{"error": {"message": "found"}}]});
        assert_eq!(nested_message(&payload, 0).as_deref(), Some("found"));
        assert_eq!(nested_message(&json!({"note": "text"}), 0), None);
    }
}
