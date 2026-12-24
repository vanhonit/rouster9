//! The Rust side of rust/testkit/claude-e2e-diff.mjs: `claude_e2e_probe <cases.json> <out.jsonl>`.
//! The chat core with the real Claude executor, the real token refresh and the real stream
//! transform, over scripted answers. Every token is fake and nothing reaches the network.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt as _;
use nr_chat_core::handle_chat_core;
use nr_chat_core::live_stream::LiveStream;
use nr_chat_core::recorders::{HooksState, NoBypass, Savers, Trace};
use nr_chat_core::seams::{Callbacks, ChatExecutor, CredentialRefresher, Logger};
use nr_chat_core::sse_stream::{SseIo, SseStreamOptions};
use nr_chat_core::streaming::{StreamCompletionCtx, stream_completion};
use nr_executors::base::{ExecuteArgs, Executor};
use nr_executors::hooks::{Hooks as ExecHooks, OnFire};
use nr_executors::token_refresh::refresh_provider_credentials;
use nr_executors::transport::{BodyStream, read_body};
use nr_executors::{
    ClaudeExecutor, ExecError, ExecFailure, Transport, UpstreamRequest, UpstreamResponse,
};
use serde_json::{Map, Value, json};
use tokio::runtime::Runtime;

const PROVIDER: &str = "claude";
/// A wait up to this long ends at once; a longer timer (a deadline) never fires.
const SHORT_TIMER_MS: f64 = 10_000.0;

struct FakeHooks;
impl ExecHooks for FakeHooks {
    fn now_ms(&mut self) -> f64 {
        nr_xlate_shared::rng::now_ms()
    }
    fn dbg(&mut self, _tag: &str, _msg: &str) {}
    fn log(&mut self, _level: &str, _tag: &str, _msg: &str) {}
    fn random_uuid(&mut self) -> String {
        String::new()
    }
    fn tls_ready(&mut self) -> bool {
        false
    }
    fn set_timer(&mut self, ms: f64, on_fire: OnFire) -> u64 {
        if ms <= SHORT_TIMER_MS {
            on_fire();
        }
        0
    }
    fn clear_timer(&mut self, _handle: u64) {}
    fn sleep(&mut self, _ms: f64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

/// Anthropic: records each request and gives the next scripted answer.
struct FakeAnthropic {
    sent: Vec<Value>,
    answers: VecDeque<Value>,
}

impl Transport for FakeAnthropic {
    fn supports(&self, _request: &UpstreamRequest) -> Result<(), String> {
        Ok(())
    }
    fn fetch(
        &mut self,
        request: UpstreamRequest,
    ) -> Pin<Box<dyn Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>> {
        // The original's trace has no `body` key when the request has none: mirror that.
        let mut row = json!({
            "ev": "fetch",
            "method": request.method,
            "url": request.url,
            "headers": request.headers,
        });
        if let Some(body) = &request.body {
            row["body"] = json!(body);
        }
        self.sent.push(row);
        let answer = self.answers.pop_front();
        Box::pin(async move {
            let answer = answer.ok_or_else(|| ExecError::error("no scripted answer left"))?;
            let headers: Vec<(String, String)> = answer["headers"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| (name.clone(), value.as_str().unwrap_or("").to_owned()))
                .collect();
            let chunks: Vec<Result<Vec<u8>, ExecError>> = match answer["chunks"].as_array() {
                Some(chunks) => chunks.iter().map(|chunk| bytes(&chunk["text"])).collect(),
                None => vec![bytes(&answer["body"])],
            };
            Ok(UpstreamResponse {
                status: answer["status"].as_u64().unwrap_or(200) as u16,
                headers,
                body: Box::pin(futures_util::stream::iter(chunks)),
            })
        })
    }
}

fn bytes(text: &Value) -> Result<Vec<u8>, ExecError> {
    Ok(text.as_str().unwrap_or("").as_bytes().to_vec())
}

/// What `LiveExecutor` of rust/app/src/units/nr_chat_live.rs does for Claude, over the scripted
/// transport: the Claude executor and the shared token refresh, as the live server builds them.
struct ClaudeChat<'a> {
    runtime: &'a Runtime,
    executor: ClaudeExecutor,
    anthropic: FakeAnthropic,
    credentials: Value,
    /// The registry's `forceStream` for the provider: its answers are always SSE.
    forces_stream: bool,
    stream: Option<BodyStream>,
}

impl ChatExecutor for ClaudeChat<'_> {
    fn execute(&mut self, args: Value) -> Result<Value, String> {
        self.credentials = args["credentials"].clone();
        // As `LiveExecutor` pipes (nr_chat_live.rs:460-464): on the core's `stream`, which is true
        // unless the client said false; a provider that forces streaming answers a client that
        // asked for JSON with SSE, which the core reads as JSON instead (`read_as_json`).
        let read_as_json = self.forces_stream && args["clientRequestedStreaming"] == false;
        let piped = !read_as_json && args["stream"] == true;
        let args = ExecuteArgs {
            value: args,
            signal: None,
        };
        let mut hooks = FakeHooks;
        let call = Executor::execute(&mut self.executor, args, &mut hooks, &mut self.anthropic);
        let mut output = self
            .runtime
            .block_on(call)
            .map_err(|failure| match failure {
                ExecFailure::Thrown(error) => error.to_string_js(),
                ExecFailure::Unsupported(reason) => reason,
            })?;
        let status = output.response.status;
        let headers: Map<String, Value> = output
            .response
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        let (body, chunks) = if piped && (200..300).contains(&status) {
            let empty: BodyStream = Box::pin(futures_util::stream::empty());
            self.stream = Some(std::mem::replace(&mut output.response.body, empty));
            (Value::Null, json!([]))
        } else {
            let bytes = self
                .runtime
                .block_on(read_body(&mut output.response))
                .map_err(|error| error.to_string_js())?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            (json!(text), json!([text]))
        };
        Ok(json!({
            "response": {"status": status, "headers": headers, "body": body, "chunks": chunks},
            "url": output.url,
            "headers": output.headers,
            "transformedBody": output.transformed_body,
            "responseFormat": nr_jsw::undefined(),
        }))
    }
    fn refresh_credentials(&mut self) -> Option<Value> {
        let mut hooks = FakeHooks;
        let refresh = refresh_provider_credentials(
            PROVIDER,
            &self.credentials,
            &mut hooks,
            &mut self.anthropic,
        );
        let value = self.runtime.block_on(refresh).ok()?;
        (!value.is_null()).then_some(value)
    }
    fn parse_error(&mut self, response: &Value) -> Option<Value> {
        let body = response["body"].as_str().unwrap_or("");
        Executor::parse_error(&self.executor, response.clone(), json!(body)).ok()
    }
}

struct Retry;
impl CredentialRefresher for Retry {}

#[derive(Default)]
struct Refreshed(Vec<Value>);
impl Callbacks for Refreshed {
    fn on_request_success(&mut self, _credentials: &Value) {}
    fn on_credentials_refreshed(&mut self, new_credentials: &Value) {
        self.0
            .push(json!({"ev": "refreshed", "credentials": new_credentials}));
    }
    fn on_disconnect(&mut self) {}
}

struct Quiet;
impl Logger for Quiet {
    fn debug(&mut self, _tag: &str, _message: &str) {}
    fn line(&mut self, _req_tag: &str, _icon: &str, _text: &str) {}
    fn error_line(&mut self, _req_tag: &str, _icon: &str, _text: &str) {}
    fn fmt_think(&self, _thinking: &Value) -> String {
        String::new()
    }
    fn tag_for_session(&self, _seed: &str) -> String {
        String::new()
    }
}

fn core_hooks() -> HooksState {
    HooksState {
        now: nr_xlate_shared::rng::now_ms(),
        rng: 1,
        next_timer: 1,
        trace: Trace(Arc::new(Mutex::new(Vec::new()))),
    }
}

/// The app's pump (`streaming_body`) without its threads: the client's text and the token counts.
fn pump(
    case: &Value,
    outcome: &Value,
    chunks: Vec<Vec<u8>>,
) -> Result<(String, Vec<Value>), String> {
    let formats = &outcome["streamFormats"];
    let (provider, model) = (json!(PROVIDER), case["model"].clone());
    let connection = case["connectionId"].clone();
    let agent = case["headers"]["user-agent"].as_str().unwrap_or("");
    let options = if nr_chat_core::streaming::translates_stream(PROVIDER, formats, agent) {
        SseStreamOptions::translate(
            formats["target"].clone(),
            formats["source"].clone(),
            provider.clone(),
            formats["toolNameMap"].clone(),
            model.clone(),
            connection.clone(),
            case["body"].clone(),
            nr_jsw::undefined(),
            formats["customToolNames"].clone(),
            outcome["credentials"].clone(),
            false,
        )
    } else {
        SseStreamOptions::passthrough(
            provider.clone(),
            model.clone(),
            connection.clone(),
            case["body"].clone(),
            nr_jsw::undefined(),
            json!({"$map": []}),
            false,
        )
    };
    let mut hooks = core_hooks();
    let name = model.as_str().unwrap_or("").to_owned();
    let mut live = LiveStream::new(options, PROVIDER, &name, 360_000.0, &mut hooks)?;
    let context = StreamCompletionCtx {
        provider,
        model,
        connection_id: connection,
        api_key: nr_jsw::undefined(),
        endpoint: case["endpoint"].clone(),
        translated_body: case["body"].clone(),
        detail_id: None,
        started_at_ms: 0.0,
    };
    let mut usage_rows = Vec::new();
    let mut complete = |content: Value, tokens: Value, ttft: Value| {
        let done = stream_completion(&context, &content, &tokens, &ttft, &mut || 1.0);
        usage_rows.extend(
            done.usage
                .map(|row| json!({"ev": "usage", "tokens": row["tokens"]})),
        );
    };
    let mut usage = Trace(Arc::new(Mutex::new(Vec::new())));
    let (mut io_hooks, mut logger) = (core_hooks(), Quiet);
    let mut io = SseIo {
        hooks: &mut io_hooks,
        usage: &mut usage,
        req_logger: None,
        dbg: &mut |_, _| {},
        on_stream_complete: Some(&mut complete),
        on_terminal: None,
        time_string: &mut || String::new(),
    };
    let mut out = Vec::new();
    live.start(&mut hooks, &mut logger);
    for chunk in chunks {
        live.on_raw_chunk(&chunk, &mut io, &mut out, &mut hooks, &mut logger);
    }
    live.on_upstream_eof(&mut io, &mut out, &mut hooks, &mut logger);
    Ok((out.concat(), usage_rows))
}

fn header(response: &Value, wanted: &str) -> Value {
    let pairs = response["headers"].as_array().into_iter().flatten();
    pairs
        .filter(|pair| {
            pair[0]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
        })
        .map(|pair| pair[1].clone())
        .next()
        .unwrap_or(Value::Null)
}

fn run_case(runtime: &Runtime, case: &Value) -> Result<Value, String> {
    let answers = case["upstream"].as_array().cloned().unwrap_or_default();
    let mut chat = ClaudeChat {
        runtime,
        executor: ClaudeExecutor::default(),
        anthropic: FakeAnthropic {
            sent: Vec::new(),
            answers: answers.into(),
        },
        credentials: Value::Null,
        forces_stream: nr_jsw::truthy(
            &nr_xlate_shared::providers_registry::provider(PROVIDER)["forceStream"],
        ),
        stream: None,
    };
    // `sourceFormatOverride` is null for an OpenAI body: the body's own shape decides.
    let source = if case["format"] == "openai" {
        Value::Null
    } else {
        case["format"].clone()
    };
    let call = json!({
        "body": case["body"],
        "modelInfo": {"provider": PROVIDER, "model": case["model"]},
        "credentials": case["credentials"],
        "connectionId": case["connectionId"],
        "clientRawRequest": {
            "endpoint": case["endpoint"],
            "body": case["body"],
            "headers": case["headers"],
        },
        "rtkEnabled": true,
        "sourceFormatOverride": source,
    });
    let trace = Trace(Arc::new(Mutex::new(Vec::new())));
    let mut callbacks = Refreshed::default();
    let outcome = handle_chat_core(
        call,
        &mut core_hooks(),
        &mut trace.clone(),
        &mut trace.clone(),
        &mut trace.clone(),
        &mut Retry,
        &mut Savers,
        &NoBypass,
        &mut chat,
        &mut callbacks,
    )
    .map_err(|error| error.to_string())?;
    let mut rows = callbacks.0;
    for row in trace.0.lock().map_err(|error| error.to_string())?.iter() {
        if row["fn"] == "saveRequestUsage" {
            rows.push(json!({"ev": "usage", "tokens": row["args"][0]["tokens"]}));
        }
    }
    let response = &outcome["response"];
    let success = outcome["success"] != false;
    let body = match chat.stream.take() {
        Some(stream) if success => {
            let chunks: Vec<Result<Vec<u8>, ExecError>> = runtime.block_on(stream.collect());
            let (text, usage) = pump(case, &outcome, chunks.into_iter().flatten().collect())?;
            rows.extend(usage);
            text
        }
        _ => match &response["body"] {
            Value::String(text) => text.clone(),
            other => nr_jsw::stringify(other),
        },
    };
    // cch is blanked in the comparison (it hashes a random session id): prove it separately by
    // recomputing the port's cch over the signed body it sent, with the placeholder restored.
    let cch_check = chat.anthropic.sent.iter().rev().find_map(|row| {
        let body = row["body"].as_str()?;
        let signed = serde_json::from_str::<Value>(body).ok()?;
        let billing = signed["system"].as_array()?.iter().position(|b| {
            b["text"]
                .as_str()
                .is_some_and(|t| t.contains("x-anthropic-billing-header"))
        })?;
        // Restore only the cch value to the placeholder, from the emitted text.
        let text = signed["system"][billing]["text"].as_str()?;
        let at = text.find("cch=")?;
        let value: String = text[at + 4..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        let mut restored = signed.clone();
        restored["system"][billing]["text"] =
            json!(text.replace(&format!("cch={value};"), "cch=00000;"));
        let placeholder = nr_jsw::stringify(&restored);
        let computed = nr_xlate_shared::utils_claude_cloaking::compute_cch(json!(placeholder)).ok();
        Some(json!({"placeholder": placeholder, "cch": computed, "emitted": value}))
    });
    Ok(json!({
        "id": case["id"],
        "cch": cch_check,
        "sent": chat.anthropic.sent,
        "rows": rows,
        "answer": {
            "ev": "answer",
            "success": success,
            "status": response["status"],
            "type": header(response, "content-type"),
            "error": outcome.get("error").filter(|e| !nr_jsw::is_undefined(e)),
            "resetsAtMs": outcome.get("resetsAtMs").filter(|e| !nr_jsw::is_undefined(e)),
            "body": body,
        },
        "unused": chat.anthropic.answers.len(),
    }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(&args[1])?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let mut lines = String::new();
    for case in cases.as_array().into_iter().flatten() {
        let row = run_case(&runtime, case)
            .unwrap_or_else(|error| json!({"id": case["id"], "failure": error}));
        lines.push_str(&nr_jsw::stringify(&row));
        lines.push('\n');
    }
    std::fs::write(&args[2], lines)?;
    Ok(())
}
