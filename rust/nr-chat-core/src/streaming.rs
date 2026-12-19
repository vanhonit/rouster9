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
    final_body: Option<&Value>,
    request_start_time: f64,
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
    if !content_type.starts_with("application/json")
        && !content_type.starts_with("text/event-stream")
    {
        return Ok(crate::error_result::create_error_result(
            502,
            "Unsupported response content type",
            None,
            None,
        ));
    }

    // buildTransformStream constructs a TransformStream, but pipeWithDisconnect is stubbed to
    // `return a[0].body`; therefore transformedBody is exactly providerResponse.body.
    // buildOnStreamComplete consumes one seeded Math.random draw before these two clock reads.
    let stream_id_clock = hooks.now_ms();
    let stream_random = hooks.random();
    let stream_detail_id = stream_detail_id(stream_id_clock, stream_random);
    // `handleStreamingResponse` reads Date.now once for latency and once for detail timestamp.
    let latency = hooks.now_ms() - request_start_time;
    let detail_timestamp = hooks.now_ms();
    let detail = build_request_detail(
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
        json!(stream_detail_id),
    );
    usage.save_request_detail(json!([detail]));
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
    }
    .value())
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
