use nr_chat_core::live_stream::{DEBUG_TAG, LiveStream};
use nr_chat_core::recorders::{
    HooksState, NoBypass, NoCallbacks, Refresh, Savers, ScriptedExecutor, Trace,
};
use nr_chat_core::seams::{Hooks, Logger, PendingHandle, UsageStore};
use nr_chat_core::sse_stream::{SseIo, SseStreamOptions};
use nr_chat_core::stream_controller::PipeEffect;
use nr_chat_core::streaming::{StreamCompletionCtx, stream_completion};
use nr_chat_core::{STUB_EXIT, handle_chat_core};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::process;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

fn encode_row(value: &Value) -> String {
    fn is_array_index(key: &str) -> bool {
        if key.is_empty() || (key.len() > 1 && key.starts_with('0')) {
            return false;
        }
        let Ok(index) = key.parse::<u64>() else {
            return false;
        };
        index < 4_294_967_295 && index.to_string() == key
    }

    fn write(value: &Value, out: &mut String) {
        if nr_jsw::is_undefined(value) {
            // `rust/testkit/f2-shared.mjs:10-11`: undefined is retained in recorded rows.
            out.push_str("{\"$undefined\":true}");
            return;
        }
        match value {
            Value::Null => out.push_str("null"),
            Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Value::Number(v) => out.push_str(&nr_jsw::stringify(&Value::Number(v.clone()))),
            Value::String(v) => out.push_str(&serde_json::to_string(v).expect("string")),
            Value::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            Value::Object(object) => {
                out.push('{');
                let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
                keys.sort_by_key(|key| {
                    if is_array_index(key) {
                        key.parse::<u64>().unwrap_or(u64::MAX)
                    } else {
                        u64::MAX
                    }
                });
                // Stable sorting preserves insertion order for non-index properties.
                let mut first = true;
                for key in keys {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    out.push_str(&serde_json::to_string(key).expect("key"));
                    out.push(':');
                    write(&object[key], out);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write(value, &mut out);
    out
}

#[cfg(test)]
mod encode_tests {
    use super::encode_row;
    use serde_json::json;

    #[test]
    fn keeps_undefined_keys_and_array_elements_in_js_order() {
        let value = json!({"b": {"$undefined": true}, "2": "two", "1": "one", "a": [
            {"$undefined": true}, "ok"
        ]});
        assert_eq!(
            encode_row(&value),
            r#"{"1":"one","2":"two","b":{"$undefined":true},"a":[{"$undefined":true},"ok"]}"#
        );
    }

    #[test]
    fn exec_json_stringify_drops_undefined_but_usage_encoding_keeps_marker() {
        let value = json!({"ev":"exec","providerOverrides":{"$undefined":true}});
        assert_eq!(nr_jsw::stringify(&value), r#"{"ev":"exec"}"#);
        let usage = json!({"ev":"usage","args":[{"$undefined":true}]});
        assert_eq!(
            encode_row(&usage),
            r#"{"ev":"usage","args":[{"$undefined":true}]}"#
        );
    }
}

/// f2-shared.mjs `F2.clock` / `F2.randomState` for the F7b(c) unstubbed arm (the same
/// `Rc<Cell>` pair f5_stream_probe.rs uses, so one shared state serves the probe's `Hooks`
/// AND the `nr_xlate_shared::rng` override the shared helpers read, e.g. `fixInvalidId`).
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

struct ArmHooks {
    runtime: Runtime,
    trace: Trace,
    next_timer: Rc<Cell<u64>>,
}

impl Hooks for ArmHooks {
    fn now_ms(&mut self) -> f64 {
        self.runtime.now()
    }

    fn random(&mut self) -> f64 {
        self.runtime.random()
    }

    /// `HooksState::uuid` verbatim (the loader's crypto fake draws the same 16 bytes).
    fn uuid(&mut self) -> String {
        let mut b = [0_u8; 16];
        for x in &mut b {
            *x = (self.runtime.random() * 256.0).floor() as u8;
        }
        b[6] = (b[6] & 15) | 64;
        b[8] = (b[8] & 63) | 128;
        let h = b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        format!(
            "{}-{}-{}-{}-{}",
            &h[0..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..32]
        )
    }

    /// `HooksState::set_timer` verbatim (the f2-shared timer shim records the delay under
    /// `ms`), with the id counter shared through `Rc<Cell<u64>>`.
    fn set_timer(&mut self, delay_ms: f64) -> u64 {
        let id = self.next_timer.get();
        self.next_timer.set(id + 1);
        self.trace
            .push(json!({"ev":"timer","op":"set","id":id,"ms":delay_ms}));
        id
    }

    fn clear_timer(&mut self, id: u64) {
        self.trace.push(json!({"ev":"timer","op":"clear","id":id}));
    }
}

/// Forwards every `UsageStore` call to the trace and remembers the handle the core's
/// `trackPendingRequest` returned, so the arm can drive `pendingTouch`/`pendingFinish`.
/// The unstubbed arm's store: forwards to `Trace`, remembers the pending handle, and asks the
/// core to DEFER the streaming placeholder so the arm can save it after the pipe start
/// (streamingHandler.js:104 pipe, :106 save — the loader-stubbed path has no pipe).
struct ProbeUsage {
    inner: Trace,
    handle: Option<PendingHandle>,
}

impl UsageStore for ProbeUsage {
    fn track_pending(&mut self, args: Value) -> Option<PendingHandle> {
        let handle = self.inner.track_pending(args);
        if handle.is_some() {
            self.handle = handle;
        }
        handle
    }
    fn pending_finish(&mut self, id: u64, failed: bool) {
        self.inner.pending_finish(id, failed);
    }
    fn pending_touch(&mut self, id: u64) {
        self.inner.pending_touch(id);
    }
    fn append_request_log(&mut self, args: Value) {
        self.inner.append_request_log(args);
    }
    fn save_request_detail(&mut self, args: Value) {
        self.inner.save_request_detail(args);
    }
    fn save_request_usage(&mut self, args: Value) {
        self.inner.save_request_usage(args);
    }
    fn save_usage_stats(&mut self, args: Value) {
        self.inner.save_usage_stats(args);
    }
    fn defer_stream_placeholder(&mut self) -> bool {
        true
    }
}

/// The controller's status lines (`logStream`/CTRL dbg) — the F3 loader's recorderLogger
/// emits no rows for them, so the arm's logger stays silent too.
struct QuietLogger;

impl Logger for QuietLogger {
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

/// Applies the machine's effects, recording rows instead of side effects (the arm's
/// counterpart of the app pump's `run_effects`). Transform-time dbg rows already landed
/// through the `dbg` seam while the call was running — effects are applied in the order
/// the machine returned them, no reordering.
fn apply_effects(
    effects: Vec<PipeEffect>,
    live: &mut LiveStream,
    hooks: &mut dyn Hooks,
    trace: &Trace,
) {
    for effect in effects {
        match effect {
            PipeEffect::Debug(message) => {
                trace.push(json!({"ev":"dbg","tag":DEBUG_TAG,"msg":message}));
            }
            PipeEffect::ArmTimer {
                generation: _,
                delay_ms,
            } => {
                let id = hooks.set_timer(delay_ms as f64);
                live.watchdog.timer_armed(id);
            }
            PipeEffect::ClearTimer(id) => hooks.clear_timer(id),
            // The controller fired onActivity (the touch callback) before the transform.
            PipeEffect::Activity => {}
            // streamHandler.js:225-227: handleError already ran inside the machine;
            // AbortWriter is the upstream writable, separately closed by Abort.
            PipeEffect::HandleError | PipeEffect::AbortWriter => {}
            // No live executor here: the request signal has nothing left to cut.
            PipeEffect::Abort | PipeEffect::CancelReader => {}
            PipeEffect::EmitTerminal => {
                // No `set_terminal` writer in this arm; the bytes would go to the sink.
                if let Some(terminal) = live.take_terminal() {
                    let message = live.watchdog.abort_message().to_owned();
                    let _ = terminal(&message);
                }
            }
            // The sink close/finish rows come from the loader-tap positions in the arm.
            PipeEffect::CloseOutput | PipeEffect::ErrorOutput => {}
        }
    }
}

/// The F7b(c) unstubbed-stream arm (selected only when `scenario.unstubbedStream == true`):
/// the SAME `handle_chat_core` call as the stub arm — but with the real F7 `LiveStream`
/// driven over the scripted upstream chunks instead of the stubbed `pipeWithDisconnect`,
/// so the real `streamHandler.js`/`stream.js` port rows (dbg/timer/sink/detail/usage) reach
/// the trace. The node probe equivalent is `f3-node-probe.mjs --unstubbed-stream`.
/// `runtime`/`next_timer` are the SAME instances the core call used (the Node run has one
/// continuous clock and timer counter across the whole probe).
fn run_unstubbed_arm(
    scenario: &Value,
    value: &Value,
    trace: &Trace,
    runtime: Runtime,
    next_timer: Rc<Cell<u64>>,
    probe_usage: ProbeUsage,
) {
    let clock = runtime.clone();
    let random = runtime.clone();
    // Clones for the upstream-tap sink (built per chunk below), taken before `runtime` and
    // `next_timer` move into the arm's hooks.
    let sink_runtime = runtime.clone();
    let sink_next_timer = Rc::clone(&next_timer);
    nr_xlate_shared::rng::set_overrides(
        Some(Rc::new(move || clock.now())),
        Some(Rc::new(move || random.random())),
    );
    let mut hooks = ArmHooks {
        runtime: runtime.clone(),
        trace: trace.clone(),
        next_timer: Rc::clone(&next_timer),
    };
    let mut io_hooks = ArmHooks {
        runtime: runtime.clone(),
        trace: trace.clone(),
        next_timer,
    };
    let provider = scenario
        .get("provider")
        .cloned()
        .unwrap_or_else(|| json!("openai"));
    let model = scenario
        .get("model")
        .cloned()
        .unwrap_or_else(|| json!("gpt-4o"));
    let provider_str = provider.as_str().unwrap_or_default().to_owned();
    let model_str = nr_jsw::js_to_string(&model);
    let call = scenario.get("call").cloned().unwrap_or_else(|| json!({}));
    let body = call.get("body").cloned().unwrap_or_else(|| json!({}));
    let connection_id = call
        .get("connectionId")
        .cloned()
        .unwrap_or_else(|| json!("f3-connection"));
    // The core deferred the placeholder (streamingHandler.js:104 pipe, THEN :106 save): its
    // `streamDetailId` is on the outcome; the row itself is computed and saved below, after
    // the pipe start, so its two clock reads land where the real JS reads them.
    let placeholder = nr_chat_core::streaming::StreamPlaceholder::from_value(value)
        .expect("deferred streaming placeholder on the outcome");
    let detail_id = Some(placeholder.detail_id.clone());
    let formats = &value["streamFormats"];
    let source = formats.get("source").cloned().unwrap_or(Value::Null);
    let target = formats.get("target").cloned().unwrap_or(Value::Null);
    // `streamingHandler.js:38` needsTranslation, with the loader's isDebugEnabled=true.
    let options = if source != target {
        SseStreamOptions::translate(
            target,
            source,
            provider.clone(),
            formats.get("toolNameMap").cloned().unwrap_or(Value::Null),
            model.clone(),
            connection_id.clone(),
            body.clone(),
            nr_jsw::undefined(),
            formats
                .get("customToolNames")
                .cloned()
                .unwrap_or(Value::Null),
            value.get("credentials").cloned().unwrap_or(Value::Null),
            true,
        )
    } else {
        SseStreamOptions::passthrough(
            provider.clone(),
            model.clone(),
            connection_id.clone(),
            body.clone(),
            nr_jsw::undefined(),
            json!({"$map": []}),
            true,
        )
    };
    // The controller's `startTime` is the core's `chatCore.js:365` read (handed out with the
    // deferred placeholder); only `lastChunkAt`/`t0` are read here, in JS order.
    let mut live = match LiveStream::new_with_start_time(
        options,
        &provider_str,
        &model_str,
        360_000.0,
        &mut hooks,
        placeholder.controller_start_time,
    ) {
        Ok(live) => live,
        Err(error) => {
            trace.push(json!({"ev": "error", "message": error}));
            return;
        }
    };
    // `chatCore.js:367-368` onActivity/onFinish through the controller, shaped by the
    // f3-loader taps: activity rows precede the touch; onFinish only finishes (the loader's
    // `finish` row is the harness's, pushed with the close row after the pipe ends).
    if let Some(handle) = probe_usage.handle {
        let mut finish_trace = trace.clone();
        let finish_id = handle.id;
        let mut activity_trace = trace.clone();
        let activity_id = handle.id;
        live.controller.set_callbacks(
            Some(Box::new(move || {
                finish_trace.pending_finish(finish_id, false)
            })),
            Some(Box::new(move || {
                activity_trace.push(json!({"ev":"sink","op":"activity"}));
                activity_trace.pending_touch(activity_id);
            })),
        );
    }
    let mut probe_usage = probe_usage;
    let mut req_logger = trace.clone();
    let mut logger = QuietLogger;
    // streamingHandler.js's onStreamComplete reads the clock at its own sites inside
    // `stream_completion` (latency, detail timestamp, silent usage timestamp) — the same
    // scripted clock the rest of the arm reads, in the source's order.
    let completion_clock = runtime.clone();
    // requestStartTime is the core's first clock read (core.rs handle_chat_core).
    let clock_start = scenario
        .get("clockStart")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let completion_ctx = StreamCompletionCtx {
        provider: provider.clone(),
        model: model.clone(),
        connection_id: connection_id.clone(),
        api_key: nr_jsw::undefined(),
        endpoint: json!("/v1/chat/completions"),
        translated_body: body.clone(),
        detail_id,
        // requestStartTime is the core's first clock read (core.rs handle_chat_core).
        started_at_ms: clock_start + 1.0,
    };
    let mut completion_trace = trace.clone();
    let mut complete = move |content: Value, tokens: Value, ttft: Value| {
        let clock = completion_clock.clone();
        let completion = stream_completion(&completion_ctx, &content, &tokens, &ttft, &mut || {
            clock.now()
        });
        // finalizeStream calls saveRequestDetail, then saveUsageStats — the rows land
        // here, in call order (streamingHandler.js:140-155).
        completion_trace.save_request_detail(json!([completion.detail]));
        if let Some(usage_row) = completion.usage {
            completion_trace.save_request_usage(json!([usage_row]));
        }
    };
    // `chatCore.js:563` onTerminal: trackDone — at the [DONE] frame and again in
    // finalizeStream; both fire where the machine runs them.
    let mut terminal_trace = trace.clone();
    let terminal_id = probe_usage.handle;
    let mut terminal = move || {
        let Some(handle) = terminal_id else { return };
        terminal_trace.pending_finish(handle.id, false);
    };
    let mut time = || "00:00:00".to_owned();
    let dbg_trace = trace.clone();
    let mut dbg = move |tag: &str, msg: &str| {
        dbg_trace.push(json!({"ev":"dbg","tag":tag,"msg":msg}));
    };

    // streamHandler.js:230-231: armStall before piping, then the pipe-start debug line.
    let effects = live.start(&mut hooks, &mut logger);
    apply_effects(effects, &mut live, &mut hooks, trace);
    // streamingHandler.js:106: the placeholder row — AFTER the pipe start (its `lastChunkAt`/
    // `t0` reads are what the real JS interleaves before these two reads).
    probe_usage.save_request_detail(json!([placeholder.detail(&mut hooks)]));
    // Each chunk's converted bytes become sink `write` rows as soon as this chunk's effects
    // are applied (the app pump sends `out` after `run_effects` — the same order here).
    // `pending_sink` accumulates the converted text for the result row.
    let pending_sink = Rc::new(RefCell::new(String::new()));
    for chunk in value["response"]["body"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
    {
        let bytes = chunk_bytes(chunk);
        let mut out = Vec::new();
        // The upstream tap (dbg/timer rows) is its own stage BEFORE the transform
        // (streamHandler.js:238-254): `on_raw_chunk_with` hands the tap effects to the sink
        // first. The sink records rows and hands the armed id back; the machine records it
        // on the watchdog BEFORE the transform, so a transform error's clear names the
        // freshly armed deadline (no delayed acknowledgement).
        let effects = {
            let mut io = SseIo {
                hooks: &mut io_hooks,
                usage: &mut probe_usage,
                req_logger: Some(&mut req_logger),
                dbg: &mut dbg,
                on_stream_complete: Some(&mut complete),
                on_terminal: Some(&mut terminal),
                time_string: &mut time,
            };
            let tap_trace = trace.clone();
            let mut tap_hooks = ArmHooks {
                runtime: sink_runtime.clone(),
                trace: trace.clone(),
                next_timer: Rc::clone(&sink_next_timer),
            };
            let mut sink = move |effect: PipeEffect| match effect {
                PipeEffect::Debug(message) => {
                    tap_trace.push(json!({"ev":"dbg","tag":DEBUG_TAG,"msg":message}));
                    None
                }
                PipeEffect::ArmTimer { delay_ms, .. } => {
                    let id = tap_hooks.set_timer(delay_ms as f64);
                    Some(id)
                }
                PipeEffect::ClearTimer(id) => {
                    tap_hooks.clear_timer(id);
                    None
                }
                // The controller fired onActivity (the touch callback) before the
                // transform; the tap effect itself is only a marker.
                PipeEffect::Activity => None,
                other => {
                    // No other tap effect exists (streamHandler.js:238-254); fail loudly
                    // rather than silently dropping a new one.
                    panic!("unexpected upstream-tap effect {other:?}");
                }
            };
            live.on_raw_chunk_with(
                &bytes,
                &mut io,
                &mut out,
                &mut hooks,
                &mut logger,
                &mut sink,
            )
        };
        apply_effects(effects, &mut live, &mut hooks, trace);
        {
            let mut sink = pending_sink.borrow_mut();
            for text in std::mem::take(&mut out) {
                trace.push(json!({"ev":"sink","op":"write","data":text}));
                sink.push_str(&text);
            }
        }
    }
    let mut out = Vec::new();
    // The EOF sink mirrors the app pump (streamHandler.js:253 then :229): the tap's EOF
    // debug and stall clear land BEFORE the flush's own rows, the complete debug and
    // clear BEFORE the controller's onFinish. EOF effects are debug/clear rows only (no
    // arming), so the sink's `Some` arm is defensive and anything else fails loudly.
    let effects = {
        let mut io = SseIo {
            hooks: &mut io_hooks,
            usage: &mut probe_usage,
            req_logger: Some(&mut req_logger),
            dbg: &mut dbg,
            on_stream_complete: Some(&mut complete),
            on_terminal: Some(&mut terminal),
            time_string: &mut time,
        };
        let sink_trace = trace.clone();
        let mut sink_hooks = ArmHooks {
            runtime: sink_runtime.clone(),
            trace: trace.clone(),
            next_timer: Rc::clone(&sink_next_timer),
        };
        let mut sink = move |effect: PipeEffect| match effect {
            PipeEffect::Debug(message) => {
                sink_trace.push(json!({"ev":"dbg","tag":DEBUG_TAG,"msg":message}));
                None
            }
            PipeEffect::ClearTimer(id) => {
                sink_hooks.clear_timer(id);
                None
            }
            PipeEffect::ArmTimer { delay_ms, .. } => {
                let id = sink_hooks.set_timer(delay_ms as f64);
                Some(id)
            }
            other => panic!("unexpected upstream-EOF effect {other:?}"),
        };
        live.on_upstream_eof_with(&mut io, &mut out, &mut hooks, &mut logger, &mut sink)
    };
    apply_effects(effects, &mut live, &mut hooks, trace);
    // The flush's own converted bytes (none for a fully drained passthrough) reach the sink
    // after the machine's effects, as in the app pump.
    {
        let mut sink = pending_sink.borrow_mut();
        for text in out {
            trace.push(json!({"ev":"sink","op":"write","data":text}));
            sink.push_str(&text);
        }
    }
    // The loader taps `handleComplete` as a `close` row and its onFinish as a `finish` row;
    // both wrap the real machine call, so they land after `on_upstream_eof` returned.
    trace.push(json!({"ev":"sink","op":"close"}));
    trace.push(json!({"ev":"sink","op":"finish"}));

    // driveSink's result row: the accumulated converted SSE text.
    let mut content = String::new();
    let written = pending_sink.borrow().clone();
    for line in written.split('\n') {
        let trimmed = line.trim();
        if !trimmed.starts_with("data:") || trimmed[5..].trim() == "[DONE]" {
            continue;
        }
        #[expect(
            clippy::collapsible_if,
            reason = "Preserve the stub arm's sink-accumulation shape"
        )]
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed[5..].trim()) {
            if let Some(text) = parsed
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|choices| choices.first())
                .and_then(|choice| choice.get("delta"))
                .and_then(|delta| delta.get("content"))
                .and_then(Value::as_str)
            {
                content.push_str(text);
            }
        }
    }
    let response = &value["response"];
    if content.is_empty() {
        trace.push(json!({
            "ev": "result",
            "ok": true,
            "status": response["status"],
            "headers": response["headers"],
        }));
    } else {
        trace.push(json!({
            "ev": "result",
            "ok": true,
            "status": response["status"],
            "headers": response["headers"],
            "content": content,
        }));
    }
    nr_xlate_shared::rng::clear_overrides();
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let scenario: Value = serde_json::from_str(&fs::read_to_string(&args[1]).expect("scenario"))
        .expect("scenario JSON");
    let trace = Trace(Arc::new(Mutex::new(Vec::new())));
    let mut call = scenario.get("call").cloned().unwrap_or_else(|| json!({}));
    let provider = scenario
        .get("provider")
        .cloned()
        .unwrap_or_else(|| json!("openai")); // f3-node-probe.mjs call default.
    call["modelInfo"] = json!({"provider":provider,"model":scenario.get("model").cloned().unwrap_or_else(|| json!("gpt-4o"))}); // f3-node-probe.mjs call defaults.
    if !call.get("credentials").is_some_and(Value::is_object) {
        call["credentials"] = json!({"accessToken":"<placeholder>","refreshToken":"<placeholder>","providerSpecificData":{}});
    } // f3-node-probe.mjs.
    if !call.get("connectionId").is_some() {
        call["connectionId"] = json!("f3-connection");
    } // f3-node-probe.mjs.
    let body = call.get("body").cloned().unwrap_or(nr_jsw::undefined());
    if call.get("clientRawRequest").is_none() {
        call["clientRawRequest"] = json!({"endpoint":"/v1/chat/completions","body":body,"headers":{"content-type":"application/json","accept":scenario.get("accept").cloned().unwrap_or_else(|| json!("application/json"))}}); // f3-node-probe.mjs.
    }
    let stub_output = args[2].ends_with("/r.jsonl");
    let unstubbed_stream = scenario.get("unstubbedStream").and_then(Value::as_bool) == Some(true);
    let result;
    if unstubbed_stream {
        // F7b(c) unstubbed arm: the same core call, a ProbeUsage so the arm learns the
        // pending handle, then the real LiveStream over the scripted chunks. One shared
        // Runtime + timer counter for both phases (the Node run has one continuous clock).
        let runtime = Runtime {
            clock: Rc::new(Cell::new(
                scenario
                    .get("clockStart")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            )),
            random_state: Rc::new(Cell::new(
                scenario.get("seed").and_then(Value::as_u64).unwrap_or(1) as u32,
            )),
        };
        let next_timer = Rc::new(Cell::new(1_u64));
        let mut hooks = ArmHooks {
            runtime: runtime.clone(),
            trace: trace.clone(),
            next_timer: Rc::clone(&next_timer),
        };
        // NOTE: no `nr_xlate_shared::rng::set_overrides` here — the shared translate hub's
        // session capture would start drawing from this Runtime DURING the core call, while
        // the loader-stubbed Node run consumes nothing there. The overrides start with the
        // LiveStream phase (run_unstubbed_arm), whose transform really reads them.
        let mut refresh = Refresh {
            scenario: scenario.clone(),
            trace: trace.clone(),
        };
        let mut savers = Savers;
        let mut executor = ScriptedExecutor {
            scenario: scenario.clone(),
            trace: trace.clone(),
            provider: provider.as_str().unwrap_or_default().to_owned(),
            next_upstream: 0,
        };
        let mut probe_usage = ProbeUsage {
            inner: trace.clone(),
            handle: None,
        };
        result = handle_chat_core(
            call,
            &mut hooks,
            &mut probe_usage,
            &mut trace.clone(),
            &mut trace.clone(),
            &mut refresh,
            &mut savers,
            &NoBypass,
            &mut executor,
            &mut NoCallbacks,
        );
        let Ok(value) = result else {
            trace.push(json!({"ev":"result","ok":false,"error":{"name":"Unsupported","message":"unstubbed arm needs an ok core call"}}));
            write_rows(&args, &trace, stub_output);
            process::exit(0);
        };
        if !value["response"]["body"].is_array() {
            trace.push(
                json!({"ev":"probe_error","message":"unstubbed arm needs a scripted chunks body"}),
            );
            write_rows(&args, &trace, stub_output);
            process::exit(0);
        }
        run_unstubbed_arm(&scenario, &value, &trace, runtime, next_timer, probe_usage);
    } else {
        let mut hooks = HooksState {
            now: scenario
                .get("clockStart")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            rng: scenario.get("seed").and_then(Value::as_u64).unwrap_or(1) as u32,
            next_timer: 1,
            trace: trace.clone(),
        };
        let mut refresh = Refresh {
            scenario: scenario.clone(),
            trace: trace.clone(),
        };
        let mut savers = Savers;
        let mut executor = ScriptedExecutor {
            scenario: scenario.clone(),
            trace: trace.clone(),
            provider: provider.as_str().unwrap_or_default().to_owned(),
            next_upstream: 0,
        };
        result = handle_chat_core(
            call,
            &mut hooks,
            &mut trace.clone(),
            &mut trace.clone(),
            &mut trace.clone(),
            &mut refresh,
            &mut savers,
            &NoBypass,
            &mut executor,
            &mut NoCallbacks,
        );
        if stub_output {
            trace.push(match result { Ok(value) => json!({"ev":"result","ok":true,"value":value}), Err(error) => json!({"ev":"result","ok":false,"error":{"name":"Unsupported","message":error.to_string()}}) });
        } else {
            match result {
                Ok(value) => {
                    let response = &value["response"];
                    let body_chunks: Vec<&Value> = match &response["body"] {
                        Value::Array(chunks) => chunks.iter().collect(),
                        body => vec![body],
                    };
                    for chunk in &body_chunks {
                        trace.push(
                            json!({"ev":"sink","op":"write","data":chunk.as_str().unwrap_or("")}),
                        );
                    }
                    trace.push(json!({"ev":"sink","op":"close"}));
                    let mut usage_value: Option<Value> = None;
                    let mut content = String::new();
                    for chunk in &body_chunks {
                        for line in chunk.as_str().unwrap_or("").split('\n') {
                            let trimmed = line.trim();
                            if !trimmed.starts_with("data:") || trimmed[5..].trim() == "[DONE]" {
                                continue;
                            }
                            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed[5..].trim()) {
                                if let Some(u) =
                                    parsed.get("usage").filter(|u| u.is_object()).filter(|u| {
                                        u.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0)
                                            > 0
                                            || u.get("completion_tokens")
                                                .and_then(Value::as_i64)
                                                .unwrap_or(0)
                                                > 0
                                    })
                                {
                                    usage_value = Some(u.clone());
                                }
                                if let Some(t) = parsed
                                    .get("choices")
                                    .and_then(Value::as_array)
                                    .and_then(|a| a.first())
                                    .and_then(|c| c.get("delta"))
                                    .and_then(|d| d.get("content"))
                                    .and_then(Value::as_str)
                                {
                                    content.push_str(t);
                                }
                            }
                        }
                    }
                    if let Some(tokens) = usage_value {
                        trace.push(
                            json!({"ev":"usage","fn":"saveUsageStats","args":[{"tokens":tokens}]}),
                        );
                    } else {
                        trace.push(json!({"ev":"usage","fn":"appendRequestLog","args":[{"status":"200 OK","tokens":null}]}));
                    }
                    if value["success"] == json!(false) {
                        trace.push(json!({"ev":"result","ok":true,"status":response["status"],"headers":response["headers"],"error":value["error"],"resetsAtMs":value["resetsAtMs"]}));
                    } else if !content.is_empty() {
                        trace.push(json!({"ev":"result","ok":true,"status":response["status"],"headers":response["headers"],"content":content}));
                    } else {
                        trace.push(json!({"ev":"result","ok":true,"status":response["status"],"headers":response["headers"]}));
                    }
                }
                Err(error) => {
                    // A JS error class in front of the text is a throw of the original.
                    let text = error.to_string();
                    let (name, message) = match text.split_once(": ") {
                        Some(("TypeError", message)) => ("TypeError", message),
                        _ => ("Unsupported", text.as_str()),
                    };
                    trace.push(
                        json!({"ev":"result","ok":false,"error":{"name":name,"message":message}}),
                    );
                }
            }
        }
    }
    write_rows(&args, &trace, stub_output);
    if !stub_output {
        process::exit(0);
    }
    process::exit(STUB_EXIT);
}

fn write_rows(args: &[String], trace: &Trace, stub_output: bool) {
    let rows = trace.0.lock().expect("trace lock");
    let text = if stub_output {
        // f3-exec-diff.mjs selftest checks the pre-port single-row stub contract.
        encode_row(rows.last().expect("result row")) + "\n"
    } else {
        // `rust/testkit/f3-shared.mjs:11,15` encodes usage/rlog args first; the
        // probe's `rust/testkit/f3-node-probe.mjs:70` then applies JSON.stringify.
        rows.iter()
            .map(|row| {
                if matches!(
                    row.get("ev").and_then(Value::as_str),
                    Some("usage" | "rlog")
                ) {
                    encode_row(row)
                } else {
                    nr_jsw::stringify(row)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    fs::write(&args[2], text).expect("output");
}
