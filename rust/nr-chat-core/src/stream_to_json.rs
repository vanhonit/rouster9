//! Port of `open-sse/transformer/streamToJsonConverter.js:10-103`.
use crate::seams::Hooks;
use serde_json::{Value, json};

fn process(message: &str, state: &mut State) {
    if message.trim().is_empty() {
        return;
    }
    let event = message
        .lines()
        .find_map(|line| line.strip_prefix("event:").map(str::trim));
    let data = message
        .lines()
        .find_map(|line| line.strip_prefix("data:").map(str::trim));
    let (Some(event), Some(data)) = (event, data) else {
        return;
    };
    if data == "[DONE]" {
        return;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(data) else {
        return;
    };
    match event {
        "response.created" => {
            if let Some(id) = parsed.get("response").and_then(|v| v.get("id")) {
                state.response_id = id.as_str().unwrap_or_default().to_owned();
            }
            if let Some(created) = parsed.get("response").and_then(|v| v.get("created_at")) {
                state.created = created.as_i64().unwrap_or(state.created);
            }
        }
        "response.output_text.delta" => {
            let text = parsed
                .get("delta")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let item = state.items.entry(0).or_insert_with(|| json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":""}]}));
            if let Some(content) = item
                .get_mut("content")
                .and_then(Value::as_array_mut)
                .and_then(|v| v.first_mut())
            {
                let old = content
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                content["text"] = json!(format!("{old}{text}"));
            }
        }
        "response.output_item.done" => {
            let index = parsed
                .get("output_index")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            state.items.insert(
                index,
                parsed.get("item").cloned().unwrap_or_else(|| json!(null)),
            );
        }
        "response.completed" | "response.done" => {
            state.status = "completed".to_owned();
            if let Some(usage) = parsed.get("response").and_then(|v| v.get("usage")) {
                state.usage["input_tokens"] = json!(
                    usage
                        .get("input_tokens")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                );
                state.usage["output_tokens"] = json!(
                    usage
                        .get("output_tokens")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                );
                state.usage["total_tokens"] = json!(
                    usage
                        .get("total_tokens")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                );
            }
        }
        "response.failed" => state.status = "failed".to_owned(),
        _ => {}
    }
}

struct State {
    response_id: String,
    created: i64,
    status: String,
    usage: Value,
    items: std::collections::BTreeMap<usize, Value>,
}

// `runtimeConfig.js:56`: `RESPONSES_JSON_IDLE_TIMEOUT_MS = envMs("RESPONSES_JSON_IDLE_TIMEOUT_MS", 120 * 1000)`.
const RESPONSES_JSON_IDLE_TIMEOUT_MS: f64 = 120_000.0;

/// `convertResponsesStreamToJson`; chunks are the scripted body pieces exposed by the executor.
pub fn convert_responses_stream_to_json(chunks: &[Value], hooks: &mut dyn Hooks) -> Value {
    // `streamToJsonConverter.js:60`: Date.now() initializes the response creation time.
    let mut state = State {
        response_id: String::new(),
        created: (hooks.now_ms() / 1000.0).floor() as i64,
        status: "in_progress".to_owned(),
        usage: json!({"input_tokens":0,"output_tokens":0,"total_tokens":0}),
        items: std::collections::BTreeMap::new(),
    };
    let mut buffer = String::new();
    // `responsesJsonIdleTimeout.js:10-24` (upstream dbbb5c57): every `reader.read()` races a
    // `RESPONSES_JSON_IDLE_TIMEOUT_MS` deadline (`runtimeConfig.js:56`: `envMs` of
    // "RESPONSES_JSON_IDLE_TIMEOUT_MS", default 120 * 1000) that is cleared in the `finally`.
    // The chunks here are already buffered, so each read resolves at once: arm, then clear.
    // The deadline branch (reject + `reader.cancel`) is unreachable on a buffered chunk; the
    // live adapter owns it. The env is read through the hook at call time, as the source does.
    let idle_timeout_ms = nr_xlate_shared::config_runtime_config::env_ms(
        hooks.env_var("RESPONSES_JSON_IDLE_TIMEOUT_MS").as_deref(),
        RESPONSES_JSON_IDLE_TIMEOUT_MS,
    );
    for chunk in chunks {
        let timer = hooks.set_timer(idle_timeout_ms);
        hooks.clear_timer(timer);
        buffer.push_str(chunk.as_str().unwrap_or_default());
        let mut parts = buffer.split("\n\n").map(str::to_owned).collect::<Vec<_>>();
        buffer = parts.pop().unwrap_or_default();
        for part in parts {
            process(&part, &mut state);
        }
    }
    // `streamToJsonConverter.js:69-72`: the loop's LAST `read()` returns `done` and breaks —
    // it raced the deadline too (`readResponsesJsonChunk(reader)` arms before every read).
    let timer = hooks.set_timer(idle_timeout_ms);
    hooks.clear_timer(timer);
    if !buffer.trim().is_empty() {
        process(&buffer, &mut state);
    }
    let output = state.items.into_values().collect::<Vec<_>>();
    let id = if state.response_id.is_empty() {
        // `streamToJsonConverter.js:96`: Date.now() then Math.random() build the fallback ID.
        let now = hooks.now_ms() as i64;
        let random = hooks.random();
        format!(
            "resp_{now}_{}",
            crate::streaming::js_base36_fraction(random)[..6].to_owned()
        )
    } else {
        state.response_id
    };
    json!({"id":id,"object":"response","created_at":state.created,"status":state.status,"output":output,"usage":state.usage})
}

#[cfg(test)]
mod tests {
    use super::*;
    struct H {
        n: f64,
    }
    impl Hooks for H {
        fn now_ms(&mut self) -> f64 {
            self.n += 1.0;
            self.n
        }
        fn random(&mut self) -> f64 {
            0.5
        }
        fn uuid(&mut self) -> String {
            String::new()
        }
    }
    #[test]
    fn converts_text_and_usage() {
        let mut h = H { n: 0.0 };
        let v = convert_responses_stream_to_json(
            &[
                json!("event: response.output_text.delta\ndata: {\"delta\":\"x\"}\n\n"),
                json!(
                    "event: response.completed\ndata: {\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n\n"
                ),
            ],
            &mut h,
        );
        assert_eq!(v["status"], "completed");
        assert_eq!(v["usage"]["input_tokens"], 1);
    }
}
