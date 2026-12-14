//! Rust side of the A3 differential harness (`rust/testkit/a3-diff.mjs`).
//!
//! Usage: `probe '<config-json>'` with HOME / DATA_DIR / MACHINE_ID_SALT from the environment.
//! Config: `{"ops": [...], "trace": "<file>", "results": "<file>", "dump": "<file>"}`.
//!
//! The op list, the trace format, the deterministic clock and the value encoding are the
//! contract with `rust/testkit/a3-node-probe.mjs`; the harness compares the two outputs.
use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nr_db::clock::FakeClock;
use nr_db::services::{ApiKeyGen, Deps, EnvSource, PricingSource, UuidGen};
use nr_db::{Clock, Error, Recorder, Result, js};
use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

// ---------------------------------------------------------------- config
#[derive(serde::Deserialize)]
struct Config {
    ops: Vec<Value>,
    trace: String,
    results: String,
    runtime: Option<String>,
}

// ---------------------------------------------------------------- production timer driver
struct ManualTimer {
    due: i64,
    order: u64,
    callback: Option<Box<dyn FnOnce() + Send + 'static>>,
}

struct ManualTimers {
    clock: Arc<FakeClock>,
    next_id: AtomicU64,
    timers: Mutex<HashMap<u64, ManualTimer>>,
}

impl ManualTimers {
    fn new(clock: Arc<FakeClock>) -> Self {
        Self {
            clock,
            next_id: AtomicU64::new(1),
            timers: Mutex::new(HashMap::new()),
        }
    }

    fn fire_until(&self, target: i64) {
        loop {
            let next = {
                let mut timers = self.timers.lock().unwrap_or_else(|p| p.into_inner());
                let id = timers
                    .iter()
                    .filter(|(_, timer)| timer.due <= target && timer.callback.is_some())
                    .min_by_key(|(_, timer)| (timer.due, timer.order))
                    .map(|(id, _)| *id);
                id.and_then(|id| timers.remove(&id))
            };
            let Some(mut timer) = next else { break };
            self.clock.set_now(self.clock.raw_now().max(timer.due));
            if let Some(callback) = timer.callback.take() {
                callback();
            }
            if nr_db::runtime::exited() {
                break;
            }
        }
    }
}

impl nr_db::runtime::TimerDriver for ManualTimers {
    fn schedule(&self, delay_ms: i64, callback: Box<dyn FnOnce() + Send + 'static>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let due = self.clock.raw_now() + delay_ms.max(0);
        self.timers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                id,
                ManualTimer {
                    due,
                    order: id,
                    callback: Some(callback),
                },
            );
        id
    }

    fn cancel(&self, id: u64) {
        if let Some(timer) = self
            .timers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&id)
        {
            timer.callback = None;
        }
    }
}

// ---------------------------------------------------------------- deterministic clock

// ---------------------------------------------------------------- deterministic randomness
/// The original names savepoints `sp_${Math.random().toString(36).slice(2)}`; the Node probe
/// pins `Math.random` to 0.5 (→ "i"). Savepoint names never reach the trace.
struct DetRandom;

impl nr_db::RandomSource for DetRandom {
    /// nodeSqliteAdapter.js:66: every transaction draws `Math.random()` once for its name.
    fn savepoint_suffix(&self) -> String {
        nr_db::js::to_string_radix36(nr_db::runtime::math_random())
            .get(2..)
            .unwrap_or("")
            .to_string()
    }
    fn random_bytes(&self, n: usize) -> Vec<u8> {
        vec![0u8; n]
    }
}

// ---------------------------------------------------------------- canonical value encoding
/// `undefined` → the marker; a non-integral float → `{"$f": "<JS String(n)>"}`; an integral
/// float → the integer. The Node probe encodes the same way, so the two JSON lines are equal.
fn canon(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::from(i)
            } else if let Some(u) = n.as_u64() {
                Value::from(u)
            } else {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if f == f.trunc() && f.is_finite() {
                    Value::from(f as i64)
                } else {
                    json!({ "$f": js::number_to_string(f) })
                }
            }
        }
        // As JSON.stringify prints it: an `undefined` array element is null, an `undefined`
        // object property is dropped.
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|x| {
                    if js::is_undefined(x) {
                        Value::Null
                    } else {
                        canon(x)
                    }
                })
                .collect(),
        ),
        Value::Object(o) if js::is_undefined(v) => v.clone(),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, x)| !js::is_undefined(x))
                .map(|(k, x)| (k.clone(), canon(x)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A value as one JSON text in the harness' canonical form (JS property order and number
/// printing, see `canon`).
fn encode_json(v: &Value) -> String {
    js::to_json_text(&canon(v))
}

fn encode_result(v: &Value) -> Value {
    if js::is_undefined(v) {
        return json!(null);
    }
    json!({ "v": canon(v) })
}

// ---------------------------------------------------------------- trace writer
// One handle for everything that reaches the trace: the adapter calls (through the
// `Recorder`) and the ported code's `console` lines (through the `tracing` layer). A single
// `Mutex<File>` keeps the two in call order; two handles on one file interleaved them.
type TraceFile = Arc<Mutex<File>>;

fn trace_line(file: &TraceFile, line: String) {
    let mut f = file.lock().unwrap_or_else(|p| p.into_inner());
    let _ = writeln!(f, "{line}");
}

struct FileRecorder {
    file: TraceFile,
}

impl Recorder for FileRecorder {
    fn record(&self, event: Value) {
        // The parameters as the Node probe's wrapper sees them: an `undefined` argument is
        // encoded as null by the canonical encoder.
        let event = match &event {
            Value::Object(_) => {
                let mut e = event.clone();
                if let Some(Value::Array(p)) = e.get_mut("p") {
                    for v in p.iter_mut() {
                        if js::is_undefined(v) {
                            *v = Value::Null;
                        }
                    }
                }
                e
            }
            _ => event,
        };
        trace_line(&self.file, encode_json(&event));
    }
}

/// The `stats_event` target of the ported usage repository: its `event` field, as text.
struct EventVisitor<'a> {
    value: &'a mut String,
}

impl tracing::field::Visit for EventVisitor<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "event" {
            *self.value = format!("{value:?}").trim_matches('"').to_string();
        }
    }
}

/// `tracing` events (the ported code's `console.log` / `console.warn` / `console.error`) as the
/// Node probe records them: `{"c":"log"|"warn"|"error","args":[...]}`.
struct TraceLayer {
    file: TraceFile,
}

/// The event's fields as text: `message` and, when the ported code passes one, `extra` (the
/// `console.log(text, arg)` argument: a string as typed, anything else as JSON text).
struct MessageVisitor<'a> {
    text: &'a mut String,
    extra: &'a mut Option<String>,
}

impl tracing::field::Visit for MessageVisitor<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        let text = match text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            Some(inner) => inner.to_string(),
            None => text,
        };
        match field.name() {
            "message" => *self.text = text,
            "extra" => *self.extra = Some(text),
            _ => {}
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for TraceLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        // sqlx logs every statement through `tracing` itself (target `sqlx::query`); only the
        // ported code's own `console` lines belong in the trace.
        if event.metadata().target().starts_with("sqlx") {
            return;
        }
        // `statsEmitter.emit(event)` (usageRepo.js): one line, as the Node probe's wrapper records it.
        if event.metadata().target() == "stats_event" {
            let mut event_name = String::new();
            event.record(&mut EventVisitor {
                value: &mut event_name,
            });
            trace_line(
                &self.file,
                encode_json(&json!({"c":"event","args":[event_name]})),
            );
            return;
        }
        let mut text = String::new();
        let mut extra: Option<String> = None;
        event.record(&mut MessageVisitor {
            text: &mut text,
            extra: &mut extra,
        });
        let method = match *event.metadata().level() {
            tracing::Level::WARN => "warn",
            tracing::Level::ERROR => "error",
            _ => "log",
        };
        // `console.<method>(text, extra)`: the Node probe records a non-string argument in the
        // canonical encoding; the ported code passes it as JSON text.
        let mut console_args = vec![Value::String(text)];
        if let Some(x) = extra {
            match serde_json::from_str::<Value>(&x) {
                Ok(value) => console_args.push(canon(&value)),
                Err(_) => console_args.push(Value::String(x)),
            }
        }
        trace_line(
            &self.file,
            encode_json(&json!({ "c": method, "args": console_args })),
        );
    }
}

// ---------------------------------------------------------------- fakes for the injected services
struct SeqUuid(AtomicI64);
impl UuidGen for SeqUuid {
    fn uuid_v4(&self) -> String {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        format!("00000000-0000-4000-8000-{n:012}")
    }
}

/// The Node probe swaps `src/shared/utils/apiKey.js` for the same function.
struct FakeApiKey;
impl ApiKeyGen for FakeApiKey {
    fn generate_api_key_with_machine(&self, machine_id: &str) -> Result<Value> {
        Ok(
            json!({ "key": format!("sk-fake-{machine_id}-0000000000000000000000000000"), "displayName": "FAKE****0000" }),
        )
    }
}

/// The Node probe swaps `open-sse/providers/pricing.js` + `catalogOverride.js` for these.
struct FakePricing;
impl PricingSource for FakePricing {
    fn provider_pricing(&self) -> Value {
        json!({ "fakeprov": { "fake-model": { "prompt_tokens": 1, "completion_tokens": 2 }, "other": { "prompt_tokens": 5 } } })
    }
    /// The comparisons of the fake are strict (`===`), as in a3-shared.mjs.
    fn resolve_pricing(&self, provider: &Value, model: &Value) -> Value {
        if provider == &json!("fakeprov") && model == &json!("fake-model") {
            json!({ "prompt_tokens": 1, "completion_tokens": 2 })
        } else if model == &json!("free-model") {
            json!(0)
        } else {
            Value::Null
        }
    }
    fn is_free_model(&self, model: &Value) -> bool {
        model == &json!("free-model")
    }
    fn catalog_pricing(&self, provider: &Value, model: &Value) -> Option<Value> {
        (provider == &json!("catprov") && model == &json!("cat-model"))
            .then(|| json!({ "prompt_tokens": 9, "completion_tokens": 9, "source": "catalog" }))
    }
    fn calculate_cost_from_tokens(&self, tokens: &Value, pricing: &Value) -> f64 {
        let p = js::get(tokens, "prompt_tokens").as_f64().unwrap_or(0.0);
        let c = js::get(tokens, "completion_tokens").as_f64().unwrap_or(0.0);
        let pp = js::get(pricing, "prompt_tokens").as_f64().unwrap_or(0.0);
        let cp = js::get(pricing, "completion_tokens")
            .as_f64()
            .unwrap_or(0.0);
        p * pp + c * cp
    }
}

struct MapEnv(HashMap<String, String>);
impl EnvSource for MapEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

// ---------------------------------------------------------------- the run
struct State {
    driver: nr_db::Driver,
}

fn resolve(state: &Option<State>, vars: &HashMap<String, Value>, v: &Value) -> Value {
    match v {
        Value::String(s) if s.starts_with('$') => {
            let mut path = s[1..].split('.');
            let head = path.next().unwrap_or("");
            // As the Node probe resolves it: a missing variable or path is `undefined`, not null
            // (`cur == null ? undefined : cur[part]`).
            let mut cur = match (head, vars.get(head)) {
                ("db", _) => match state {
                    Some(_) => json!({ "db": true }),
                    None => Value::Null,
                },
                (_, Some(found)) => found.clone(),
                _ => js::undefined(),
            };
            for part in path {
                cur = match &cur {
                    Value::Object(o) => o.get(part).cloned().unwrap_or_else(js::undefined),
                    Value::Array(a) => part
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| a.get(i).cloned())
                        .unwrap_or_else(js::undefined),
                    _ => js::undefined(),
                };
            }
            cur
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| resolve(state, vars, x)).collect()),
        Value::Object(o) if o.len() == 1 && o.get("$undefined") == Some(&Value::Bool(true)) => {
            o.clone().into()
        }
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), resolve(state, vars, x)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let config_path = std::env::args()
        .nth(1)
        .ok_or("usage: probe <probe-config.json>")?;
    let config: Config = serde_json::from_str(&std::fs::read_to_string(config_path)?)?;

    // The Node probe's clock starts at A3_FAKE_NOW - 1 and each read adds one tick, so the
    // first read is A3_FAKE_NOW; same here.
    let start = std::env::var("A3_FAKE_NOW")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1_796_915_000_000)
        - 1;
    let clock = Arc::new(FakeClock::new(start, 1));
    let production = config.runtime.as_deref() == Some("production");
    let manual_timers = if production {
        let timers = Arc::new(ManualTimers::new(clock.clone()));
        let exit_code = Arc::new(Mutex::new(None::<i32>));
        let random_counter = Arc::new(AtomicU64::new(0));
        let exit_state = exit_code.clone();
        let random_state = random_counter.clone();
        nr_db::runtime::install_production(nr_db::runtime::Production {
            timers: timers.clone(),
            exit: Arc::new(move |code| {
                *exit_state.lock().unwrap_or_else(|p| p.into_inner()) = Some(code);
            }),
            random: Arc::new(move || {
                let n = random_state.fetch_add(1, Ordering::SeqCst);
                (n % 35 + 1) as f64 / 36.0
            }),
        })
        .map_err(|_| "production runtime already installed")?;
        eprintln!("A3_PROBE runtime=production");
        Some(timers)
    } else {
        None
    };

    let trace: TraceFile = Arc::new(Mutex::new(File::create(&config.trace)?));
    tracing_subscriber::registry()
        .with(TraceLayer {
            file: trace.clone(),
        })
        .init();

    let env: HashMap<String, String> = std::env::vars().collect();
    let deps = Arc::new(Deps {
        uuid: Box::new(SeqUuid(AtomicI64::new(0))),
        api_key: Box::new(FakeApiKey),
        pricing: Box::new(FakePricing),
        env: Box::new(MapEnv(env)),
    });

    // The Node probe keeps the results in memory and writes them at the end: a process that
    // exited on the way leaves no results file at all.
    let mut results: Vec<String> = Vec::new();
    let mut state: Option<State> = None;
    let mut vars: HashMap<String, Value> = HashMap::new();
    let mut app_timer_ids: HashMap<u64, u64> = HashMap::new();
    let mut next_app_timer_id = 1u64;

    // requestDetailsRepo.js:224 registers its exit hooks when the module loads, before `init`.
    nr_db::repos::request_details_repo::ensure_shutdown_handler();

    for (i, op) in config.ops.iter().enumerate() {
        let name = op.get("call").and_then(Value::as_str).unwrap_or("");
        let raw_args = op
            .get("args")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let args: Vec<Value> = raw_args.iter().map(|a| resolve(&state, &vars, a)).collect();
        // `init` creates the state; every other op borrows it.
        let mut new_state: Option<State> = None;
        let outcome: std::result::Result<Value, Error> = (|| match name {
            "init" => {
                eprintln!(
                    "A3_PROBE cwd={:?} app_version={:?}",
                    std::env::current_dir(),
                    nr_db::backup::get_app_version()
                );
                let host = nr_paths::Host::current();
                let data_dir = nr_paths::get_data_dir(&host).map_err(Error::from)?;
                eprintln!(
                    "A3_PROBE data_dir={data_dir:?} platform={:?}",
                    host.platform
                );
                let driver = nr_db::init(
                    &host,
                    &data_dir,
                    nr_db::InitOptions {
                        clock: clock.clone(),
                        random: Arc::new(DetRandom),
                        deps: deps.clone(),
                        app_version: nr_db::backup::get_app_version(),
                        utc_offset_secs: 0,
                        recorder: Some(Box::new(FileRecorder {
                            file: trace.clone(),
                        })),
                    },
                )?;
                new_state = Some(State { driver });
                // `init` resolves to `undefined` on the Node side.
                Ok(js::undefined())
            }
            "advance" => {
                let ms = args.first().and_then(Value::as_i64).unwrap_or(0);
                if let Some(timers) = manual_timers.as_ref() {
                    let target = clock.raw_now() + ms;
                    let was_exited = nr_db::runtime::exited();
                    timers.fire_until(target);
                    // `runtime::advance` returns where an exit happens: the clock is not moved on.
                    if was_exited || !nr_db::runtime::exited() {
                        clock.set_now(clock.raw_now().max(target));
                    }
                } else {
                    nr_db::runtime::advance(&clock, ms);
                }
                Ok(js::undefined())
            }
            "timerSet" => {
                let delay = args.first().map(js::to_int32).unwrap_or(0) as i64;
                let label = args
                    .get(1)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let nested = args
                    .get(2)
                    .filter(|v| !js::is_undefined(v))
                    .map(js::to_int32);
                let trace_cb = trace.clone();
                let clock_cb = clock.clone();
                let runtime_id = nr_db::runtime::set_timeout(&clock, delay, move || {
                    trace_line(
                        &trace_cb,
                        encode_json(
                            &json!({"c":"log","args":["timer", label, clock_cb.date_now()]}),
                        ),
                    );
                    if let Some(nested) = nested {
                        let child_trace = trace_cb.clone();
                        let child_clock = clock_cb.clone();
                        let child_label = format!("{label}-child");
                        nr_db::runtime::set_timeout(&clock_cb, nested as i64, move || {
                            let line = json!({"c":"log","args":["timer", child_label, child_clock.date_now()]});
                            trace_line(&child_trace, encode_json(&line));
                        });
                    }
                });
                let app_id = next_app_timer_id;
                next_app_timer_id += 1;
                app_timer_ids.insert(app_id, runtime_id);
                Ok(json!(app_id))
            }
            "timerClear" => {
                let app_id = args.first().and_then(Value::as_u64);
                nr_db::runtime::clear_timeout(
                    app_id.and_then(|id| app_timer_ids.get(&id).copied()),
                );
                Ok(js::undefined())
            }
            "hookOn" => {
                let event = args
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let label = args
                    .get(1)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let trace_cb = trace.clone();
                let event_key = event.clone();
                nr_db::runtime::process_on(&event_key, move || {
                    let line = json!({"c":"log","args":["hook", event, label]});
                    trace_line(&trace_cb, encode_json(&line));
                });
                Ok(js::undefined())
            }
            "hookOff" => {
                nr_db::runtime::remove_all_listeners(
                    args.first().and_then(Value::as_str).unwrap_or(""),
                );
                Ok(js::undefined())
            }
            "processEmit" => {
                nr_db::runtime::emit_process(args.first().and_then(Value::as_str).unwrap_or(""));
                Ok(js::undefined())
            }
            "random" => {
                let n = args.first().and_then(Value::as_u64).unwrap_or(0);
                Ok(Value::Array(
                    (0..n)
                        .map(|_| {
                            Value::String(js::to_string_radix36(nr_db::runtime::math_random()))
                        })
                        .collect(),
                ))
            }
            "clockNow" => Ok(json!(clock.date_now())),
            "dump" => {
                // The harness dumps the file itself (a3-dump.mjs); only fold the WAL in first.
                // After an `init` that failed there is no handle: a reader sees the WAL anyway.
                if let Some(st) = state.as_ref() {
                    st.driver.get().checkpoint();
                }
                Ok(js::undefined())
            }
            _ => {
                let st = state
                    .as_ref()
                    .ok_or_else(|| Error::plain("not initialized"))?;
                match st.driver.call(name, &args) {
                    Some(r) => r,
                    None => Err(Error::plain(format!("NOT_PORTED {name}"))),
                }
            }
        })();
        if new_state.is_some() {
            state = new_state;
        }
        if let Some(var) = op.get("as").and_then(Value::as_str) {
            vars.insert(
                var.to_string(),
                match &outcome {
                    Ok(v) => v.clone(),
                    Err(_) => Value::Null,
                },
            );
        }
        let line = json!({
            "i": i,
            "call": name,
            "out": match &outcome {
                Ok(v) => encode_result(v),
                Err(e) => json!({ "e": e.to_trace() }),
            },
        });
        results.push(encode_json(&line));
        // The event loop: what an operation queued at an `await` runs before the next one; a
        // `process.exit` inside a handler ends the probe as it ends the Node process.
        nr_db::runtime::run_microtasks();
        if nr_db::runtime::exited() {
            return Ok(());
        }
    }
    let mut file = File::create(&config.results)?;
    for line in &results {
        writeln!(file, "{line}")?;
    }
    file.sync_all().ok();
    Ok(())
}
