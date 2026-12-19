//! F5 probe (ADR-050): drives `nr_chat_core::sse_stream::SseStream` over one scenario of
//! rust/testkit/f5-scenarios and writes the rows rust/testkit/f5-node-probe.mjs writes for the
//! original `open-sse/utils/stream.js`, one JSON per line in occurrence order.
//!
//! Row conventions (same encoding as f3-shared.mjs / f2-shared.mjs `enc`):
//! - `reqLogger.x(text)` is `{ev:"rlog",level:"x",args:[text]}` (`recorders::Trace`);
//! - `trackPendingRequest`/`appendRequestLog` are `{ev:"usage",fn,args}`;
//! - `dbg(tag, msg)` of debugLog.js is `{ev:"dbg",tag,msg}` (the Node probe swaps `dbg`);
//! - `setTimeout`/`clearTimeout` are f2-shared's `{ev:"timer",op:"set",id,ms}`/`{op:"clear"}`;
//! - each enqueued chunk is `{ev:"out",after:<input index or "close">,text}`;
//! - `onStreamComplete` is `{ev:"complete",content,thinking,usage,ttftAt}`.
//!
//! Clock and random: f2-shared's fake `Date.now()` adds 1 to `clockStart` per read and its
//! `Math.random` is mulberry32 from `seed`. One shared state serves both the probe's `Hooks`
//! and the `nr_xlate_shared::rng` override the shared helpers read (`ensureStreamToolCallIds`).
use nr_chat_core::recorders::Trace;
use nr_chat_core::seams::Hooks;
use nr_chat_core::sse_stream::{SseIo, SseStream, SseStreamOptions};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// f2-shared.mjs `F2.clock` and `F2.randomState`.
#[derive(Clone)]
struct Runtime {
    clock: Rc<Cell<f64>>,
    random_state: Rc<Cell<u32>>,
}

impl Runtime {
    /// `FakeDate.now()`: `F2.clock.ms += 1`.
    fn now(&self) -> f64 {
        let value = self.clock.get() + 1.0;
        self.clock.set(value);
        value
    }

    /// f2-shared.mjs `nextRandom` (mulberry32).
    fn random(&self) -> f64 {
        let state = self.random_state.get().wrapping_add(0x6D2B_79F5);
        self.random_state.set(state);
        let mut t = (state ^ (state >> 15)).wrapping_mul(state | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

struct ProbeHooks {
    runtime: Runtime,
    trace: Trace,
    next_timer: u64,
    timers: BTreeSet<u64>,
}

impl Hooks for ProbeHooks {
    fn now_ms(&mut self) -> f64 {
        self.runtime.now()
    }

    fn random(&mut self) -> f64 {
        self.runtime.random()
    }

    fn uuid(&mut self) -> String {
        let mut bytes = [0_u8; 16];
        for byte in &mut bytes {
            *byte = (self.random() * 256.0).floor() as u8;
        }
        bytes[6] = (bytes[6] & 15) | 64;
        bytes[8] = (bytes[8] & 63) | 128;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }

    /// f2-shared.mjs `setTimeout`: the delay is truncated and never negative.
    fn set_timer(&mut self, delay_ms: f64) -> u64 {
        let id = self.next_timer;
        self.next_timer += 1;
        let ms = if delay_ms.is_finite() {
            delay_ms.trunc().max(0.0)
        } else {
            0.0
        };
        self.timers.insert(id);
        self.trace
            .push(json!({"ev": "timer", "op": "set", "id": id, "ms": ms as i64}));
        id
    }

    /// f2-shared.mjs `clearTimeout`: a row only for a pending timer.
    fn clear_timer(&mut self, id: u64) {
        if self.timers.remove(&id) {
            self.trace
                .push(json!({"ev": "timer", "op": "clear", "id": id}));
        }
    }
}

/// f2-shared.mjs `enc` for the plain JSON values these rows carry: `undefined` becomes
/// `{$undefined: true}` wherever it sits.
fn enc(value: &Value) -> Value {
    if nr_jsw::is_undefined(value) {
        return json!({"$undefined": true});
    }
    match value {
        Value::Array(items) => Value::Array(items.iter().map(enc).collect()),
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                out.insert(key.clone(), enc(item));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// `scenario.x ?? null` style read for an optional member (an absent one is the JS default
/// parameter `null` of the factories).
fn or_null(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or(Value::Null)
}

fn options(scenario: &Value) -> SseStreamOptions {
    let args = scenario.get("args").cloned().unwrap_or_else(|| json!({}));
    let provider = or_null(scenario.get("provider"));
    let model = or_null(scenario.get("model"));
    let connection_id = or_null(scenario.get("connectionId"));
    let body = or_null(args.get("body"));
    let api_key = json!("<fake-key>");
    if scenario.get("mode").and_then(Value::as_str) == Some("translate") {
        let credentials = args
            .get("credentials")
            .cloned()
            .unwrap_or_else(|| json!({}));
        return SseStreamOptions::translate(
            args.get("targetFormat")
                .cloned()
                .unwrap_or_else(nr_jsw::undefined),
            args.get("sourceFormat")
                .cloned()
                .unwrap_or_else(nr_jsw::undefined),
            provider,
            Value::Null,
            model,
            connection_id,
            body,
            api_key,
            json!([]),
            credentials,
            true,
        );
    }
    SseStreamOptions::passthrough(
        provider,
        model,
        connection_id,
        body,
        api_key,
        Value::Null,
        true,
    )
}

fn chunk_bytes(chunk: &Value) -> Vec<u8> {
    match chunk {
        Value::String(text) => text.as_bytes().to_vec(),
        Value::Array(items) => items
            .iter()
            .map(|b| b.as_u64().unwrap_or(0) as u8)
            .collect(),
        _ => Vec::new(),
    }
}

fn write_rows(path: &str, trace: &Trace) {
    let rows = trace.0.lock().expect("trace lock");
    let mut text = String::new();
    for row in rows.iter() {
        text.push_str(&nr_jsw::stringify(row));
        text.push('\n');
    }
    std::fs::write(path, text).expect("write rows");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let source = std::fs::read_to_string(&args[1]).expect("scenario");
    let scenario: Value = serde_json::from_str(&source).expect("scenario JSON");
    let trace = Trace(Arc::new(Mutex::new(Vec::new())));
    // f3-shared.mjs resetF3: clockStart ?? 0, seed ?? 1.
    let clock_start = scenario
        .get("clockStart")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let seed = scenario.get("seed").and_then(Value::as_u64).unwrap_or(1) as u32;
    let runtime = Runtime {
        clock: Rc::new(Cell::new(clock_start)),
        random_state: Rc::new(Cell::new(seed)),
    };
    let clock = runtime.clone();
    let random = runtime.clone();
    nr_xlate_shared::rng::set_overrides(
        Some(Rc::new(move || clock.now())),
        Some(Rc::new(move || random.random())),
    );
    let mut hooks = ProbeHooks {
        runtime,
        trace: trace.clone(),
        next_timer: 1,
        timers: BTreeSet::new(),
    };
    let mut usage = trace.clone();
    let mut logger = trace.clone();
    let dbg_trace = trace.clone();
    let mut dbg = move |tag: &str, msg: &str| {
        dbg_trace.push(json!({"ev": "dbg", "tag": tag, "msg": msg}));
    };
    let complete_trace = trace.clone();
    let mut complete = move |content: Value, usage: Value, ttft: Value| {
        complete_trace.push(json!({
            "ev": "complete",
            "content": enc(&content),
            "thinking": enc(&content.get("thinking").cloned().unwrap_or_else(nr_jsw::undefined)),
            "usage": enc(&usage),
            "ttftAt": enc(&ttft),
        }));
    };
    let mut time_string = || "00:00:00".to_owned();
    // stream.js:61 (factory arg): `chatCore.js:563` passes `trackDone` as `onTerminal`;
    // the probe records each fire as a `terminal` row, after the transform-loop sites
    // (:188, :285, :345, :468) and finalizeStream (:116).
    let terminal_trace = trace.clone();
    let mut terminal = move || {
        terminal_trace.push(json!({"ev": "terminal"}));
    };
    let mut stream = match SseStream::new(options(&scenario)) {
        Ok(stream) => stream,
        Err(error) => {
            trace.push(json!({"ev": "error", "message": error}));
            write_rows(&args[2], &trace);
            std::process::exit(3);
        }
    };
    let chunks = scenario
        .get("chunks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut failed = false;
    for (index, chunk) in chunks.iter().enumerate() {
        let mut io = SseIo {
            hooks: &mut hooks,
            usage: &mut usage,
            req_logger: Some(&mut logger),
            dbg: &mut dbg,
            on_stream_complete: Some(&mut complete),
            on_terminal: Some(&mut terminal),
            time_string: &mut time_string,
        };
        let mut out = Vec::new();
        let result = stream.transform(&chunk_bytes(chunk), &mut io, &mut out);
        for text in out {
            trace.push(json!({"ev": "out", "after": index, "text": text}));
        }
        if let Err(error) = result {
            trace.push(json!({"ev": "error", "message": error}));
            failed = true;
            break;
        }
    }
    if !failed {
        let mut io = SseIo {
            hooks: &mut hooks,
            usage: &mut usage,
            req_logger: Some(&mut logger),
            dbg: &mut dbg,
            on_stream_complete: Some(&mut complete),
            on_terminal: Some(&mut terminal),
            time_string: &mut time_string,
        };
        let mut out = Vec::new();
        stream.flush(&mut io, &mut out);
        for text in out {
            trace.push(json!({"ev": "out", "after": "close", "text": text}));
        }
    }
    nr_xlate_shared::rng::clear_overrides();
    write_rows(&args[2], &trace);
    if failed {
        std::process::exit(3);
    }
}
