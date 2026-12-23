//! The Rust side of rust/testkit/codex-refresh-diff.mjs: `token_refresh_probe <cases.json> <out>`.
//! A step runs its calls at the same moment over one scripted login server.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use futures_util::future::join_all;
use nr_executors::hooks::{Hooks, OnFire};
use nr_executors::token_refresh::refresh_provider_credentials;
use nr_executors::{ExecError, ExecFailure, Transport, UpstreamRequest, UpstreamResponse};
use serde_json::{Value, json};

#[derive(Default)]
struct State {
    clock: f64,
    rows: Vec<Value>,
    answers: VecDeque<Value>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);

impl Fake {
    fn with<T>(&self, run: impl FnOnce(&mut State) -> T) -> T {
        run(&mut self.0.lock().unwrap())
    }
}

impl Hooks for Fake {
    fn now_ms(&mut self) -> f64 {
        self.with(|state| {
            state.clock += 1.0;
            state.clock
        })
    }
    fn dbg(&mut self, _tag: &str, _msg: &str) {}
    fn log(&mut self, level: &str, tag: &str, msg: &str) {
        let row = json!({"ev": "log", "level": level, "tag": tag, "msg": msg});
        self.with(|state| state.rows.push(row));
    }
    fn random_uuid(&mut self) -> String {
        String::new()
    }
    fn tls_ready(&mut self) -> bool {
        false
    }
    fn set_timer(&mut self, _ms: f64, _on_fire: OnFire) -> u64 {
        0
    }
    fn clear_timer(&mut self, _handle: u64) {}
    fn sleep(&mut self, _ms: f64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

impl Transport for Fake {
    fn supports(&self, _request: &UpstreamRequest) -> Result<(), String> {
        Ok(())
    }
    fn fetch(
        &mut self,
        request: UpstreamRequest,
    ) -> Pin<Box<dyn Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>> {
        let row = json!({
            "ev": "fetch",
            "method": request.method,
            "url": request.url,
            "headers": request.headers,
            "body": request.body,
        });
        let answer = self.with(|state| {
            state.rows.push(row);
            state.answers.pop_front()
        });
        Box::pin(async move {
            // The other calls of the step arrive while this one waits for the server.
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
            let answer = answer.ok_or_else(|| ExecError::error("no scripted answer left"))?;
            if let Some(message) = answer["throw"].as_str() {
                return Err(ExecError::type_error(message));
            }
            let body = answer["body"].as_str().unwrap_or("").as_bytes().to_vec();
            Ok(UpstreamResponse {
                status: answer["status"].as_u64().unwrap_or(200) as u16,
                headers: Vec::new(),
                body: Box::pin(futures_util::stream::iter([Ok(body)])),
            })
        })
    }
}

async fn call(mut fake: Fake, provider: &str, credentials: Value) -> Value {
    let mut transport = fake.clone();
    match refresh_provider_credentials(provider, &credentials, &mut fake, &mut transport).await {
        Ok(value) => json!({"ok": value}),
        Err(ExecFailure::Thrown(error)) => json!({"err": error.name}),
        Err(ExecFailure::Unsupported(reason)) => json!({"unsupported": reason}),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let input: Value = serde_json::from_str(&std::fs::read_to_string(&args[1])?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let mut lines = String::new();
    for case in input["cases"].as_array().into_iter().flatten() {
        let fake = Fake::default();
        fake.with(|state| {
            state.clock = input["clockStart"].as_f64().unwrap_or(0.0);
            state.answers = case["answers"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into();
        });
        for step in case["steps"].as_array().into_iter().flatten() {
            let calls = step["calls"].as_array().cloned().unwrap_or_default();
            fake.with(|state| state.clock += step["advanceMs"].as_f64().unwrap_or(0.0));
            let provider = case["provider"].as_str().unwrap_or("codex");
            let calls = calls.into_iter().map(|c| call(fake.clone(), provider, c));
            let results = runtime.block_on(join_all(calls));
            fake.with(|state| {
                state
                    .rows
                    .push(json!({"ev": "results", "results": results}))
            });
        }
        let (rows, left) =
            fake.with(|state| (std::mem::take(&mut state.rows), state.answers.len()));
        let row = json!({"id": case["id"], "rows": rows, "unusedAnswers": left});
        lines.push_str(&nr_jsw::stringify(&row));
        lines.push('\n');
    }
    std::fs::write(&args[2], lines)?;
    Ok(())
}
