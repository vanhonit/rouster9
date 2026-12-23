//! `open-sse/executors/claude.js`: the Claude executor over the default transport (ADR-042).
//!
//! It remembers the thinking signatures Anthropic issues, keeps signed thinking for clients that
//! cannot replay it, and resends once without restored blocks when Anthropic rejects them.

use std::collections::BTreeMap;

use futures_util::future::BoxFuture;
use futures_util::{StreamExt as _, stream};
use nr_jsw::props::opt;
use nr_jsw::{to_string, truthy};
use nr_xlate_shared::services_claude_thinking_store as thinking_store;
use serde_json::{Value, json};

use crate::base::{ExecuteArgs, ExecuteOutput, Executor};
use crate::default::DefaultExecutor;
use crate::error::ExecFailure;
use crate::hooks::Hooks;
use crate::transport::{BodyStream, Transport, UpstreamResponse, read_body};

/// Claude Code replays its own signed thinking: its signatures are remembered, not stored.
const NATIVE_CLIENT_TOOL: &str = "claude";
const BAD_REQUEST: u16 = 400;

pub struct ClaudeExecutor {
    pub default: DefaultExecutor,
}

impl Default for ClaudeExecutor {
    fn default() -> Self {
        Self {
            default: DefaultExecutor::new("claude"),
        }
    }
}

/// What a captured answer is filed under.
struct Binding {
    provider: Value,
    model: Value,
    connection_id: Value,
    store_blocks: bool,
}

impl Binding {
    /// claude.js:40-45: file the thinking of one complete answer.
    fn capture(&self, bytes: &[u8], is_stream: bool) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        let message = if is_stream {
            assemble_from_sse(text)
        } else {
            nr_jsw::parse(text)
        };
        let Some(message) = message.filter(truthy) else {
            return;
        };
        let answered = opt(&message, "model");
        let captured = json!({
            "content": opt(&message, "content"),
            "provider": self.provider,
            "model": if truthy(&answered) { &answered } else { &self.model },
            "connectionId": self.connection_id,
        });
        thinking_store::remember_claude_signatures(&captured);
        if self.store_blocks {
            // Best effort, as the source's `.catch(() => {})`.
            let _ = thinking_store::store_claude_thinking(captured);
        }
    }
}

/// claude.js:56-72: the assistant content (thinking and tool_use) from Anthropic SSE events.
/// `None` where the source throws (an event that is `null`).
fn assemble_from_sse(text: &str) -> Option<Value> {
    let mut blocks: BTreeMap<u64, Value> = BTreeMap::new();
    let mut model = Value::Null;
    for line in text.split('\n') {
        let Some(event) = line.strip_prefix("data:").and_then(nr_jsw::parse) else {
            continue;
        };
        if event.is_null() {
            return None;
        }
        let index = opt(&event, "index").as_u64();
        match opt(&event, "type").as_str() {
            Some("message_start") => {
                let named = opt(&opt(&event, "message"), "model");
                model = if truthy(&named) { named } else { Value::Null };
            }
            Some("content_block_start") => {
                if let Some(index) = index {
                    let block = nr_jsw::spread(&json!({}), &opt(&event, "content_block"));
                    blocks.insert(index, block);
                }
            }
            Some("content_block_delta") => {
                let Some(block) = index.and_then(|index| blocks.get_mut(&index)) else {
                    continue;
                };
                let delta = opt(&event, "delta");
                let field = match opt(&delta, "type").as_str() {
                    Some("thinking_delta") => "thinking",
                    Some("signature_delta") => "signature",
                    _ => continue,
                };
                let old = opt(block, field);
                let old = if truthy(&old) {
                    to_string(&old)
                } else {
                    String::new()
                };
                block[field] = json!(old + &to_string(&opt(&delta, field)));
            }
            _ => {}
        }
    }
    let content: Vec<Value> = blocks.into_values().collect();
    Some(json!({"model": model, "content": content}))
}

/// claude.js:35-48. The source reads a tee'd branch; here the client's own reads fill the copy,
/// and it is filed when the body ends. An answer that fails or that the client abandons is not
/// filed (the source would read an abandoned one to its end).
fn capture_signed_thinking(response: &mut UpstreamResponse, binding: Binding) {
    let is_stream = response
        .header("content-type")
        .is_some_and(|kind| kind.contains("text/event-stream"));
    let body = std::mem::replace(&mut response.body, Box::pin(stream::empty()));
    let state = (body, Vec::<u8>::new(), Some(binding));
    response.body = Box::pin(stream::unfold(
        state,
        move |(mut body, mut copy, mut binding): (BodyStream, _, Option<Binding>)| async move {
            match body.next().await {
                Some(chunk) => {
                    match &chunk {
                        Ok(bytes) if binding.is_some() => copy.extend_from_slice(bytes),
                        Ok(_) => {}
                        Err(_) => binding = None,
                    }
                    Some((chunk, (body, copy, binding)))
                }
                None => {
                    if let Some(binding) = binding {
                        binding.capture(&copy, is_stream);
                    }
                    None
                }
            }
        },
    ));
}

impl Executor for ClaudeExecutor {
    fn execute<'a>(
        &'a mut self,
        args: ExecuteArgs,
        hooks: &'a mut dyn Hooks,
        transport: &'a mut dyn Transport,
    ) -> BoxFuture<'a, Result<ExecuteOutput, ExecFailure>> {
        Box::pin(async move {
            let model = opt(&args.value, "model");
            let mut result = self
                .default
                .execute(args.clone(), &mut *hooks, &mut *transport)
                .await?;
            let body = opt(&args.value, "body");
            if result.response.status == BAD_REQUEST
                && thinking_store::thinking_recovery_possible(&body)
            {
                let bytes = read_body(&mut result.response)
                    .await
                    .map_err(ExecFailure::Thrown)?;
                let recovery =
                    thinking_store::thinking_recovery_body(&String::from_utf8_lossy(&bytes), &body);
                result.response.body = Box::pin(stream::iter([Ok(bytes)]));
                if let Some(recovery) = recovery {
                    if truthy(&opt(&args.value, "log")) {
                        let text = format!(
                            "claude/{} rejected restored thinking, resending without it",
                            to_string(&model)
                        );
                        hooks.log("warn", "THINKING", &text);
                    }
                    let mut again = args.clone();
                    again.value["body"] = recovery;
                    result = self
                        .default
                        .execute(again, &mut *hooks, &mut *transport)
                        .await?;
                }
            }
            if result.response.ok() && !matches!(result.response.status, 204 | 205) {
                let binding = Binding {
                    provider: self.default.base.provider.clone(),
                    model,
                    connection_id: opt(&opt(&args.value, "credentials"), "connectionId"),
                    store_blocks: opt(&args.value, "clientTool") != NATIVE_CLIENT_TOOL,
                };
                capture_signed_thinking(&mut result.response, binding);
            }
            Ok(result)
        })
    }
    fn get_base_urls(&self) -> Value {
        self.default.get_base_urls()
    }
    fn get_fallback_count(&self) -> Value {
        self.default.get_fallback_count()
    }
    fn build_url(
        &self,
        model: Value,
        stream: Value,
        index: Value,
        credentials: Value,
    ) -> Result<Value, String> {
        self.default.build_url(model, stream, index, credentials)
    }
    fn build_headers(&self, credentials: Value, stream: Value) -> Result<Value, String> {
        self.default.build_headers(credentials, stream)
    }
    fn transform_request(
        &self,
        model: Value,
        body: Value,
        stream: Value,
        credentials: Value,
    ) -> Value {
        self.default
            .transform_request(model, body, stream, credentials)
    }
    fn should_retry(&self, status: Value, index: Value) -> bool {
        self.default.should_retry(status, index)
    }
    fn refresh_credentials<'a>(
        &'a mut self,
        credentials: Value,
        log: Value,
        proxy_options: Value,
    ) -> BoxFuture<'a, Result<Value, ExecFailure>> {
        self.default
            .refresh_credentials(credentials, log, proxy_options)
    }
    fn needs_refresh(&self, credentials: Value, now_ms: Option<f64>) -> Result<Value, String> {
        self.default.needs_refresh(credentials, now_ms)
    }
    fn parse_error(&self, response: Value, body: Value) -> Result<Value, String> {
        self.default.parse_error(response, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SSE: &str = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-t-20250101\"}}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\"}}\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,",
        "\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"plan\"}}\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,",
        "\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-threads\"}}\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,",
        "\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_threads\"}}\n",
        "data: [DONE]\n",
    );

    #[test]
    fn a_turn_captured_on_one_thread_is_restored_on_another() {
        let binding = Binding {
            provider: json!("claude"),
            model: json!("claude-t"),
            connection_id: json!("conn-threads"),
            store_blocks: true,
        };
        std::thread::spawn(move || binding.capture(SSE.as_bytes(), true))
            .join()
            .expect("capture thread");
        let restored = thinking_store::restore_claude_thinking(json!({
            "toolUseIds": ["toolu_threads"],
            "provider": "claude",
            "model": "claude-t",
            "connectionId": "conn-threads"
        }));
        let block = json!({"type": "thinking", "thinking": "plan", "signature": "sig-threads"});
        assert_eq!(
            restored,
            Ok(json!([{"toolUseId": "toolu_threads", "blocks": [block]}]))
        );
        let other = thinking_store::restore_claude_thinking(json!({
            "toolUseIds": ["toolu_threads"],
            "provider": "claude",
            "model": "claude-t",
            "connectionId": "someone-else"
        }));
        assert_eq!(other, Ok(Value::Null));
    }

    #[test]
    fn a_null_event_discards_the_answer() {
        assert_eq!(assemble_from_sse("data: null\n"), None);
    }
}
