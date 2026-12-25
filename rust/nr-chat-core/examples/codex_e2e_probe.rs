//! The Rust side of rust/testkit/codex-e2e-diff.mjs: `codex_e2e_probe <cases.json> <out.jsonl>`.
//! The chat core with the real Codex executor, the real token refresh and the real stream
//! transform, over scripted answers.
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
use nr_executors::transport::{BodyStream, InlinedImages, read_body};
use nr_executors::{
    CodexExecutor, ExecError, ExecFailure, Transport, UpstreamRequest, UpstreamResponse,
};
use serde_json::{Map, Value, json};
use tokio::runtime::Runtime;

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

/// OpenAI: records each request and gives the next scripted answer.
struct FakeOpenAi {
    sent: Vec<Value>,
    answers: VecDeque<Value>,
}

/// `PNG` of codex-e2e-diff.mjs, the answer for every address that ends in ok.png.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

impl Transport for FakeOpenAi {
    fn inline_images(
        &mut self,
        urls: Vec<String>,
        timeout_ms: u64,
    ) -> Pin<Box<dyn Future<Output = InlinedImages> + Send + '_>> {
        let mut images = Vec::new();
        for url in urls {
            let found = url.ends_with("ok.png");
            images.push(found.then(|| format!("data:image/png;base64,{PNG}")));
            self.sent
                .push(json!({"ev": "image", "url": url, "timeoutMs": timeout_ms}));
        }
        Box::pin(async move { Ok(images) })
    }
    fn supports(&self, _request: &UpstreamRequest) -> Result<(), String> {
        Ok(())
    }
    fn fetch(
        &mut self,
        request: UpstreamRequest,
    ) -> Pin<Box<dyn Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>> {
        self.sent.push(json!({
            "ev": "fetch",
            "method": request.method,
            "url": request.url,
            "headers": request.headers,
            "body": request.body,
        }));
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

/// `LiveExecutor` of rust/app/src/units/nr_chat_live.rs for Codex, over the scripted transport.
struct CodexChat<'a> {
    runtime: &'a Runtime,
    executor: CodexExecutor,
    openai: FakeOpenAi,
    credentials: Value,
    stream: Option<BodyStream>,
}

impl ChatExecutor for CodexChat<'_> {
    fn execute(&mut self, args: Value) -> Result<Value, String> {
        self.credentials = args["credentials"].clone();
        let piped = args["clientRequestedStreaming"] != false && args["stream"] == true;
        let args = ExecuteArgs {
            value: args,
            signal: None,
        };
        let mut hooks = FakeHooks;
        let call = Executor::execute(&mut self.executor, args, &mut hooks, &mut self.openai);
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
        let refresh =
            refresh_provider_credentials("codex", &self.credentials, &mut hooks, &mut self.openai);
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
    let (provider, model) = (json!("codex"), case["model"].clone());
    let connection = case["connectionId"].clone();
    let agent = case["headers"]["user-agent"].as_str().unwrap_or("");
    let options = if nr_chat_core::streaming::translates_stream("codex", formats, agent) {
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
    let mut live = LiveStream::new(options, "codex", &name, 360_000.0, &mut hooks)?;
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
    let mut chat = CodexChat {
        runtime,
        executor: CodexExecutor::default(),
        openai: FakeOpenAi {
            sent: Vec::new(),
            answers: answers.into(),
        },
        credentials: Value::Null,
        stream: None,
    };
    let source = if case["format"] == "openai" {
        Value::Null
    } else {
        case["format"].clone()
    };
    let call = json!({
        "body": case["body"],
        "modelInfo": {"provider": "codex", "model": case["model"]},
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
    Ok(json!({
        "id": case["id"],
        "sent": chat.openai.sent,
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
        "unused": chat.openai.answers.len(),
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
