#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::env;
use std::fs;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use futures_util::stream;
use nr_executors::hooks::{Hooks, OnFire};
use nr_executors::registry;
use nr_executors::{
    BaseExecutor, DefaultExecutor, ExecError, ExecFailure, Executor, Transport, UpstreamRequest,
    UpstreamResponse,
};
use serde_json::{Map, Value};

#[derive(Clone)]
struct Trace(Arc<Mutex<Vec<Value>>>);
impl Trace {
    fn push(&self, v: Value) {
        self.0.lock().unwrap().push(v);
    }
}

struct Timer {
    id: u64,
    due: f64,
    callback: Option<OnFire>,
}
struct ScenarioState {
    trace: Trace,
    next: u64,
    clock: f64,
    now: f64,
    timers: Vec<Timer>,
}
impl ScenarioState {
    fn fire_next(&mut self) -> Result<(), ExecError> {
        let index = self
            .timers
            .iter()
            .enumerate()
            .filter(|(_, t)| t.callback.is_some())
            .min_by_key(|(_, t)| (t.due as i64, t.id))
            .map(|(i, _)| i);
        let Some(index) = index else {
            return Err(ExecError::error(
                "f2: the executor is pending and no timer is scheduled (deadlock)",
            ));
        };
        let timer = self.timers.remove(index);
        self.now = self.now.max(timer.due);
        self.trace
            .push(serde_json::json!({"ev":"timer","op":"fire","id":timer.id}));
        if let Some(callback) = timer.callback {
            callback();
        }
        Ok(())
    }
}
#[derive(Clone)]
struct ScenarioHooks(Arc<Mutex<ScenarioState>>);
impl Hooks for ScenarioHooks {
    fn now_ms(&mut self) -> f64 {
        let mut s = self.0.lock().unwrap();
        s.clock += 1.0;
        s.clock
    }
    fn dbg(&mut self, tag: &str, msg: &str) {
        self.0
            .lock()
            .unwrap()
            .trace
            .push(serde_json::json!({"ev":"dbg","tag":tag,"msg":msg}));
    }
    fn log(&mut self, level: &str, tag: &str, msg: &str) {
        self.0
            .lock()
            .unwrap()
            .trace
            .push(serde_json::json!({"ev":"log","level":level,"tag":tag,"msg":msg}));
    }
    fn random_uuid(&mut self) -> String {
        "00000000-0000-4000-8000-000000000000".into()
    }
    fn tls_ready(&mut self) -> bool {
        false
    }
    fn set_timer(&mut self, delay: f64, callback: OnFire) -> u64 {
        let mut s = self.0.lock().unwrap();
        let id = s.next;
        s.next += 1;
        let ms = if delay.is_finite() {
            delay.trunc().max(0.0)
        } else {
            0.0
        };
        let due = s.now + ms;
        s.timers.push(Timer {
            id,
            due,
            callback: Some(callback),
        });
        s.trace
            .push(serde_json::json!({"ev":"timer","op":"set","id":id,"ms":ms}));
        id
    }
    fn clear_timer(&mut self, id: u64) {
        let mut s = self.0.lock().unwrap();
        if let Some(t) = s.timers.iter_mut().find(|t| t.id == id)
            && t.callback.take().is_some()
        {
            s.trace
                .push(serde_json::json!({"ev":"timer","op":"clear","id":id}));
        }
    }
    fn sleep(&mut self, _ms: f64) -> Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

struct MethodHooks {
    rng: nr_executors::hooks::Rng,
    tls_ready: bool,
}
impl Hooks for MethodHooks {
    fn now_ms(&mut self) -> f64 {
        0.0
    }
    fn dbg(&mut self, _tag: &str, _msg: &str) {}
    fn log(&mut self, _level: &str, _tag: &str, _msg: &str) {}
    fn random_uuid(&mut self) -> String {
        self.rng.uuid_v4()
    }
    fn tls_ready(&mut self) -> bool {
        self.tls_ready
    }
    fn set_timer(&mut self, _delay: f64, _callback: OnFire) -> u64 {
        0
    }
    fn clear_timer(&mut self, _id: u64) {}
    fn sleep(&mut self, _ms: f64) -> Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

struct ScriptTransport {
    trace: Trace,
    steps: Arc<Mutex<VecDeque<Value>>>,
}
impl Transport for ScriptTransport {
    fn supports(&self, _request: &UpstreamRequest) -> Result<(), String> {
        Ok(())
    }
    fn fetch(
        &mut self,
        request: UpstreamRequest,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>>
    {
        let trace = self.trace.clone();
        let steps = self.steps.clone();
        Box::pin(async move {
            let headers: Vec<Value> = request
                .headers
                .iter()
                .map(|(k, v)| serde_json::json!([k, v]))
                .collect();
            trace.push(serde_json::json!({"ev":"fetch","method":request.method,"url":request.url,"headers":headers,"body":request.body,"proxy":request.proxy_options,"direct":request.direct_fetch}));
            let step = steps.lock().unwrap().pop_front().ok_or_else(|| {
                ExecError::error(format!(
                    "f2: no scripted upstream step left for {}",
                    request.url
                ))
            })?;
            if step.get("hang").and_then(Value::as_bool).unwrap_or(false) {
                request.signal.wait_aborted().await;
                return Err(request
                    .signal
                    .reason()
                    .unwrap_or_else(|| ExecError::abort("Aborted")));
            }
            if let Some(throw) = step.get("throw") {
                return Err(ExecError {
                    name: throw.as_str().unwrap_or("Error").into(),
                    message: step
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .into(),
                });
            }
            let status = step.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
            let raw = step
                .get("headers")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            trace.push(serde_json::json!({"ev":"upstream","status":status,"headers":raw}));
            let pairs = raw
                .as_object()
                .into_iter()
                .flat_map(|m| m.iter())
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").into()))
                .collect::<Vec<_>>();
            let body = step
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .as_bytes()
                .to_vec();
            Ok(UpstreamResponse {
                status,
                headers: nr_executors::headers::normalize_response_headers(&pairs),
                body: Box::pin(stream::once(async move { Ok(body) })),
            })
        })
    }
}

fn method_row(call: &Value, now_ms: Option<f64>, rng: &mut nr_executors::hooks::Rng) -> Value {
    let id = call.get("id").cloned().unwrap_or(Value::Null);
    let mut args = call
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let config = call
        .get("config")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let provider = call.get("provider").cloned().unwrap_or(Value::Null);
    let method = call.get("method").and_then(Value::as_str).unwrap_or("");
    if method == "hasSpecializedExecutor" || method == "getExecutor" {
        let name = args
            .first()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let mut row = Map::new();
        row.insert("id".into(), id);
        row.insert("after".into(), Value::Array(args));
        if method == "hasSpecializedExecutor" {
            row.insert(
                "ok".into(),
                Value::Bool(registry::has_specialized_executor(&name)),
            );
        } else {
            row.insert(
                "ok".into(),
                Value::String(
                    registry::specialized_executor_name(&name)
                        .unwrap_or("DefaultExecutor")
                        .into(),
                ),
            );
        }
        return Value::Object(row);
    }
    let is_base = call.get("exec").and_then(Value::as_str) == Some("base");
    let mut default = if is_base {
        None
    } else {
        Some(DefaultExecutor::new(provider.as_str().unwrap_or("")))
    };
    let mut base = if is_base {
        BaseExecutor::from_value(provider, config)
    } else {
        default.as_ref().unwrap().base.clone()
    };
    if let Some(patch) = call.get("configPatch") {
        base.config = nr_jsw::spread(&base.config, patch);
        if let Some(executor) = default.as_mut() {
            executor.base.config = base.config.clone();
        }
    }
    let val = |i| args.get(i).cloned().unwrap_or(Value::Null);
    let mut method_hooks = MethodHooks {
        rng: rng.clone(),
        tls_ready: call
            .get("tlsReady")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    let result = match method {
        "getProvider" => Ok(base.get_provider()),
        "getBaseUrls" => Ok(base.get_base_urls()),
        "getFallbackCount" => Ok(base.get_fallback_count()),
        "buildUrl" => {
            if let Some(executor) = default.as_ref() {
                executor.build_url(val(0), val(1), val(2), val(3))
            } else {
                base.build_url(val(0), val(1), val(2), val(3))
            }
        }
        "buildHeaders" => {
            if let Some(executor) = default.as_ref() {
                executor.build_headers_with_hooks(val(0), val(1), &mut method_hooks)
            } else {
                base.build_headers(val(0), val(1))
            }
        }
        "transformRequest" => {
            if let Some(executor) = default.as_ref() {
                // default.js:141-166 edits the caller's body in some branches; the row's
                // `after` records the body as the call left it, like the Node probe.
                let mut body = val(1);
                let result = executor.transform_request_in_place(val(0), &mut body, val(2), val(3));
                if let Some(slot) = args.get_mut(1) {
                    *slot = body;
                }
                Ok(result)
            } else {
                Ok(base.transform_request(val(0), val(1), val(2), val(3)))
            }
        }
        "usesClaudeCodeWire" => Ok(Value::Bool(default.as_ref().is_some_and(|executor| {
            executor.uses_claude_code_wire(val(0), val(1), val(2), &mut method_hooks)
        }))),
        "applyJsonSchemaFallback" => Ok(default
            .as_ref()
            .map(|executor| executor.apply_json_schema_fallback(val(0)))
            .unwrap_or(Value::Null)),
        "applyNousAttribution" => Ok(default
            .as_ref()
            .map(|executor| executor.apply_nous_attribution(val(0), val(1), val(2), val(3)))
            .unwrap_or(Value::Null)),
        "shouldRetry" => Ok(Value::Bool(base.should_retry(val(0), val(1)))),
        "needsRefresh" => {
            if let Some(executor) = default.as_ref() {
                executor.needs_refresh(val(0), now_ms)
            } else {
                base.needs_refresh(val(0), now_ms)
            }
        }
        "refreshCredentials" => {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    return serde_json::json!({"id": id, "after": args, "err": {"name":"Error", "message":error.to_string()}});
                }
            };
            match runtime.block_on(base.refresh_credentials(val(0), val(1), val(2))) {
                Ok(value) => Ok(value),
                Err(ExecFailure::Unsupported(reason)) => Err(reason),
                Err(ExecFailure::Thrown(error)) => {
                    Err(format!("{}: {}", error.name, error.message))
                }
            }
        }
        "parseError" => base.parse_error(val(0), val(1)),
        _ => Err(format!("NOT_PORTED {method}")),
    };
    let mut row = Map::new();
    row.insert("id".into(), id);
    row.insert("after".into(), Value::Array(args));
    match result {
        Ok(v) => {
            row.insert("ok".into(), v);
        }
        Err(e) => {
            // Port errors carry the JS class as a `Class: message` prefix (error.rs from_port).
            let error = nr_executors::ExecError::from_port(&e);
            row.insert(
                "err".into(),
                serde_json::json!({"name": error.name, "message": error.message}),
            );
        }
    }
    *rng = method_hooks.rng;
    Value::Object(row)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut it = env::args().skip(1);
    let first = it.next().ok_or("missing mode")?;
    let (mode, input_path, output_path) = if first == "methods" {
        (first, it.next().ok_or("input")?, it.next().ok_or("output")?)
    } else {
        ("scenario".into(), first, it.next().ok_or("output")?)
    };
    let input: Value = serde_json::from_str(&fs::read_to_string(input_path)?)?;
    let mut output = String::new();
    if mode == "methods" {
        let mut clock = input
            .get("clockStart")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let seed = input.get("seed").and_then(Value::as_u64).unwrap_or(0) as u32;
        let mut rng = nr_executors::hooks::Rng::new(seed);
        for call in input
            .get("calls")
            .and_then(Value::as_array)
            .ok_or("calls must be array")?
        {
            let now_ms = if call.get("method").and_then(Value::as_str) == Some("needsRefresh") {
                clock += 1.0;
                Some(clock)
            } else {
                None
            };
            output.push_str(&nr_jsw::stringify(&method_row(call, now_ms, &mut rng)));
            output.push('\n');
        }
    } else {
        if input.get("upstream").and_then(Value::as_array).is_none() {
            return Err("unsupported scenario".into());
        }
        let trace = Trace(Arc::new(Mutex::new(Vec::new())));
        let clock = input
            .get("clockStart")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let state = Arc::new(Mutex::new(ScenarioState {
            trace: trace.clone(),
            next: 1,
            clock,
            now: 0.0,
            timers: Vec::new(),
        }));
        let mut hooks = ScenarioHooks(state.clone());
        let mut caller_signal = None;
        let steps = Arc::new(Mutex::new(
            input
                .get("upstream")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .collect(),
        ));
        let mut transport = ScriptTransport {
            trace: trace.clone(),
            steps: steps.clone(),
        };
        let provider = input.get("provider").cloned().unwrap_or(Value::Null);
        let config = input
            .get("config")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let exec = input
            .get("exec")
            .and_then(Value::as_str)
            .unwrap_or("default");
        // f2-node-probe.mjs makeExecutor: `new DefaultExecutor(provider)` (its own execute,
        // default.js:119-132) unless the scenario asks for the base class; then configPatch.
        let patch = input.get("configPatch");
        let mut executor: Box<dyn Executor> = if exec == "base" {
            let mut base = BaseExecutor::from_value(provider, config);
            if let Some(patch) = patch {
                base.config = nr_jsw::spread(&base.config, patch);
            }
            Box::new(base)
        } else {
            let mut default = DefaultExecutor::new(provider.as_str().unwrap_or("openai"));
            if let Some(patch) = patch {
                default.base.config = nr_jsw::spread(&default.base.config, patch);
            }
            Box::new(default)
        };
        let mut args = input
            .get("args")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        if input.get("log").and_then(Value::as_bool).unwrap_or(false) {
            args["log"] = serde_json::json!(true);
        }
        if let Some(signal) = input.get("signal").and_then(Value::as_object) {
            let controller = nr_executors::AbortController::new();
            let sig = controller.signal();
            let name = signal
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Error")
                .to_owned();
            let message = signal
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or(if name == "AbortError" {
                    "Aborted"
                } else {
                    "aborted"
                })
                .to_owned();
            let trace2 = trace.clone();
            let c = controller.clone();
            hooks.set_timer(
                signal
                    .get("abortAfterMs")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                Box::new(move || {
                    trace2.push(
                        serde_json::json!({"ev":"caller_abort","name":name,"message":message}),
                    );
                    c.abort(if name == "AbortError" {
                        ExecError::abort(message)
                    } else {
                        ExecError::error(message)
                    });
                }),
            );
            caller_signal = Some(sig);
        }
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?
            .block_on(async {
                let mut future = Box::pin(executor.execute(
                    nr_executors::ExecuteArgs { value: args.clone(), signal: caller_signal },
                    &mut hooks,
                    &mut transport,
                ));
                let waker = Waker::noop();
                let mut cx = Context::from_waker(waker);
                loop {
                    match future.as_mut().poll(&mut cx) {
                        Poll::Ready(Ok(mut value)) => {
                            let body = nr_executors::transport::read_body(&mut value.response).await?;
                            let response_headers = value.response.headers.iter()
                                .map(|(k, v)| serde_json::json!([k, v])).collect::<Vec<_>>();
                            break Ok(serde_json::json!({"ev":"result","ok":true,"url":value.url,"headers":value.headers,"transformedBody":value.transformed_body,"response":{"status":value.response.status,"ok":value.response.ok(),"headers":response_headers,"body":String::from_utf8_lossy(&body)}}));
                        }
                        Poll::Ready(Err(e)) => break Err(match e {
                            nr_executors::ExecFailure::Thrown(e) => e,
                            nr_executors::ExecFailure::Unsupported(message) => ExecError::error(message),
                        }),
                        Poll::Pending => state.lock().unwrap().fire_next()?,
                    }
                }
            });
        match result {
            Ok(row) => trace.push(row),
            Err(e) => trace.push(
                serde_json::json!({"ev":"result","ok":false,"error":{"name":e.name,"message":e.message}}),
            ),
        }
        for row in trace.0.lock().unwrap().iter() {
            output.push_str(&nr_jsw::stringify(row));
            output.push('\n');
        }
    }
    fs::write(output_path, output)?;
    Ok(())
}
