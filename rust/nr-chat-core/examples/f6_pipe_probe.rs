use nr_chat_core::seams::{Hooks, Logger};
use nr_chat_core::stream_controller::{PipeEffect, RawByteWatchdog, StreamController, StreamError};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

#[derive(Default)]
struct State {
    now: f64,
    next_id: u64,
    timers: Vec<Timer>,
    rows: Vec<Value>,
}
#[derive(Clone)]
struct Timer {
    id: u64,
    due: f64,
    generation: u64,
    active: bool,
}
type Shared = Rc<RefCell<State>>;
fn emit(s: &Shared, ev: &str, fields: Value) {
    let mut row = json!({"ev":ev});
    if let (Some(dst), Some(src)) = (row.as_object_mut(), fields.as_object()) {
        dst.extend(src.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    s.borrow_mut().rows.push(row);
}
struct Probe {
    state: Shared,
}
impl Hooks for Probe {
    fn now_ms(&mut self) -> f64 {
        self.state.borrow().now
    }
    fn random(&mut self) -> f64 {
        0.0
    }
    fn uuid(&mut self) -> String {
        "f6".into()
    }
    fn set_timer(&mut self, delay: f64) -> u64 {
        let mut s = self.state.borrow_mut();
        s.next_id += 1;
        let id = s.next_id;
        let due = s.now + delay;
        s.timers.push(Timer {
            id,
            due,
            generation: 0,
            active: true,
        });
        s.rows
            .push(json!({"ev":"timer-arm","id":id,"ms":delay as i64}));
        id
    }
    fn clear_timer(&mut self, id: u64) {
        let mut s = self.state.borrow_mut();
        if let Some(t) = s.timers.iter_mut().find(|t| t.id == id && t.active) {
            t.active = false;
            s.rows.push(json!({"ev":"timer-clear","id":id}));
        }
    }
}
struct ProbeLogger {
    state: Shared,
}
impl Logger for ProbeLogger {
    fn debug(&mut self, tag: &str, message: &str) {
        emit(&self.state, "debug", json!({"tag":tag,"message":message}));
    }
    fn line(&mut self, req_tag: &str, icon: &str, text: &str) {
        emit(&self.state, "log-line", json!({"args":[req_tag,icon,text]}));
    }
    fn error_line(&mut self, req_tag: &str, icon: &str, text: &str) {
        emit(
            &self.state,
            "log-error",
            json!({"args":[req_tag,icon,text]}),
        );
    }
    fn fmt_think(&self, _: &Value) -> String {
        String::new()
    }
    fn tag_for_session(&self, seed: &str) -> String {
        seed.into()
    }
}
struct Pipe {
    state: Shared,
    hooks: Probe,
    logger: ProbeLogger,
    ctrl: StreamController,
    watchdog: RawByteWatchdog,
    provider: String,
    model: String,
    terminal: bool,
    closed: bool,
}
impl Pipe {
    fn now(&self) -> f64 {
        self.state.borrow().now
    }
    fn emit(&self, ev: &str, value: Value) {
        emit(&self.state, ev, value);
    }
    fn effects(&mut self, effects: Vec<PipeEffect>) {
        for effect in effects {
            match effect {
                PipeEffect::Debug(message) => self.logger.debug("STREAM", &message),
                PipeEffect::ArmTimer {
                    generation,
                    delay_ms,
                } => {
                    let id = self.hooks.set_timer(delay_ms as f64);
                    self.state
                        .borrow_mut()
                        .timers
                        .last_mut()
                        .expect("armed timer")
                        .generation = generation;
                    self.watchdog.timer_armed(id);
                }
                PipeEffect::ClearTimer(id) => self.hooks.clear_timer(id),
                // streamHandler.js:240: the raw-chunk tap fires the controller's
                // `onActivity` (chatCore.js:368 wires `pending?.touch`).
                PipeEffect::Activity => self.ctrl.fire_activity(),
                PipeEffect::HandleError => {
                    let e = StreamError {
                        name: "Error".into(),
                        message: self.watchdog.abort_message().into(),
                        stack: None,
                    };
                    let s = self.state.clone();
                    self.ctrl.handle_error(
                        &e,
                        &self.provider,
                        &self.model,
                        "f6",
                        &mut self.hooks,
                        &mut self.logger,
                        &mut |e| {
                            emit(
                                &s,
                                "error-callback",
                                json!({"name":e.name,"message":e.message}),
                            )
                        },
                    );
                }
                PipeEffect::Abort => {
                    let before = self.ctrl.signal().aborted();
                    self.ctrl.abort();
                    if !before && self.ctrl.signal().aborted() {
                        self.emit("signal-abort", json!({"at":self.now() as i64}));
                    }
                    if !self.closed {
                        let effects = self.watchdog.disconnected_terminal_effects(self.terminal);
                        self.effects(effects);
                    }
                }
                PipeEffect::EmitTerminal => {
                    self.emit("terminal", json!({"msg":self.watchdog.abort_message()}));
                    self.emit("output", json!({"bytes":b"terminal".to_vec()}));
                }
                PipeEffect::CloseOutput => self.close(),
                other => panic!("unsupported effect {other:?}"),
            }
        }
    }
    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            self.emit("output-close", json!({}));
        }
    }
    fn advance(&mut self, ms: f64) {
        let end = self.now() + ms;
        loop {
            let next = {
                let s = self.state.borrow();
                s.timers
                    .iter()
                    .filter(|t| t.active && t.due <= end)
                    .min_by(|a, b| a.due.total_cmp(&b.due).then(a.id.cmp(&b.id)))
                    .cloned()
            };
            let Some(t) = next else { break };
            {
                let mut s = self.state.borrow_mut();
                s.now = t.due;
                s.timers
                    .iter_mut()
                    .find(|x| x.id == t.id)
                    .expect("timer")
                    .active = false;
            }
            self.emit("timer-fire", json!({"id":t.id}));
            if t.generation == 0 {
                let before = self.ctrl.signal().aborted();
                self.ctrl.fire_disconnect_abort();
                if !before && self.ctrl.signal().aborted() {
                    self.emit("signal-abort", json!({"at":self.now() as i64}));
                }
            } else {
                let effects = self.watchdog.timeout_effects(t.generation, self.now());
                self.effects(effects);
            }
        }
        self.state.borrow_mut().now = end;
    }
    fn run(&mut self, op: &Value) {
        self.terminal = op["terminal"] == true;
        let effects = self.watchdog.start_effects(self.now());
        self.effects(effects);
        self.emit("pipe-ready", json!({}));
        for event in op["events"].as_array().into_iter().flatten() {
            self.advance(event["at"].as_f64().unwrap_or(0.0));
            if self.closed {
                continue;
            }
            match event["op"].as_str().unwrap_or("") {
                "push" => {
                    let bytes = if let Some(s) = event["chunk"].as_str() {
                        s.as_bytes().to_vec()
                    } else {
                        event["chunk"]
                            .as_array()
                            .expect("bytes")
                            .iter()
                            .map(|v| v.as_u64().expect("byte") as u8)
                            .collect()
                    };
                    let effects = self.watchdog.raw_chunk_effects(bytes.len(), self.now());
                    self.effects(effects);
                    if op["silentTransform"] != true {
                        self.emit("output", json!({"bytes":bytes}));
                    }
                }
                "eof" => {
                    let effects = self.watchdog.eof_effects(self.now());
                    self.effects(effects);
                    let effects = self.watchdog.complete_effects(self.now());
                    self.effects(effects);
                    self.ctrl.handle_complete(&mut self.hooks);
                    self.close();
                }
                other => panic!("unsupported pipe input {other}"),
            }
        }
        if let Some(reason) = op["cancel"].as_str() {
            let effects = self.watchdog.disconnect_effects(reason, self.now());
            self.effects(effects);
            let s = self.state.clone();
            self.ctrl.handle_disconnect(
                reason,
                &self.provider,
                &self.model,
                &mut self.hooks,
                &mut self.logger,
                &mut |r, d| emit(&s, "disconnect", json!({"reason":r,"duration":d as i64})),
            );
            self.close();
            // streamHandler.js:134-146: after `cancel()` two pending reads reject (the
            // reader's own `cancel()` and `writer.abort()`), and each runs the catch, which
            // calls `wrappedController.handleComplete()` (line 143, `isControllerClosed`).
            // The WRAPPED controller logs `complete` on every call (line 229); only the
            // underlying controller dedupes, so the original logs it twice here.
            for _ in 0..2 {
                let effects = self.watchdog.complete_effects(self.now());
                self.effects(effects);
                self.ctrl.handle_complete(&mut self.hooks);
            }
            self.emit("reader-cancel", json!({"reason":reason}));
        }
        if let Some(ms) = op["waitMs"].as_f64() {
            self.advance(ms);
        }
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let input: Value = serde_json::from_slice(&fs::read(&args[1])?)?;
    let state = Rc::new(RefCell::new(State::default()));
    let mut hooks = Probe {
        state: state.clone(),
    };
    let mut ctrl = StreamController::new(&mut hooks);
    // `streamHandler.js:34-35`: the controller's `onFinish`/`onActivity` (chatCore.js:367-368
    // passes `trackDone`/`pending?.touch`), recorded as rows for the Node oracle.
    {
        let finish_state = state.clone();
        let activity_state = state.clone();
        ctrl.set_callbacks(
            Some(Box::new(move || emit(&finish_state, "finish", json!({})))),
            Some(Box::new(move || {
                emit(&activity_state, "activity", json!({}))
            })),
        );
    }
    let mut pipe = Pipe {
        state: state.clone(),
        hooks,
        logger: ProbeLogger {
            state: state.clone(),
        },
        ctrl,
        watchdog: RawByteWatchdog::new(input["ops"][0]["timeout"].as_f64().unwrap_or(50.0), 0.0),
        provider: input["provider"].as_str().unwrap_or("probe").into(),
        model: input["model"].as_str().unwrap_or("model").into(),
        terminal: false,
        closed: false,
    };
    for op in input["ops"].as_array().expect("ops") {
        match op["op"].as_str().unwrap_or("") {
            "pipe" => pipe.run(op),
            "advance" => pipe.advance(op["ms"].as_f64().expect("ms")),
            other => panic!("unsupported op {other}"),
        }
    }
    pipe.emit("snapshot",json!({"connected":pipe.ctrl.is_connected(),"aborted":pipe.ctrl.signal().aborted(),"startTime":pipe.ctrl.start_time() as i64}));
    fs::write(
        &args[2],
        state
            .borrow()
            .rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )?;
    Ok(())
}
