use nr_chat_core::seams::{Hooks, Logger};
use nr_chat_core::stream_controller::{StreamController, StreamError};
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
    active: bool,
}
type Shared = Rc<RefCell<State>>;
fn emit(s: &Shared, ev: &str, fields: Value) {
    let mut row = json!({"ev": ev});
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
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let input: Value = serde_json::from_slice(&fs::read(&args[1])?)?;
    let state = Rc::new(RefCell::new(State::default()));
    let mut hooks = Probe {
        state: state.clone(),
    };
    let mut logger = ProbeLogger {
        state: state.clone(),
    };
    let provider = input["provider"].as_str().unwrap_or("probe");
    let model = input["model"].as_str().unwrap_or("model");
    let mut ctrl = StreamController::new(&mut hooks);
    // `streamHandler.js:34-35`: `createStreamController({onFinish, onActivity, ...})`;
    // chatCore.js:367-368 passes `trackDone` and `pending?.touch`. Both are recorded as
    // rows so the Node oracle can emit the same.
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
    let signal = ctrl.signal();
    let mut was_aborted = false;
    for op in input["ops"].as_array().into_iter().flatten() {
        match op["op"].as_str().unwrap_or("") {
            "disconnect" => {
                let reason = op["reason"].as_str().unwrap_or("client_closed");
                ctrl.handle_disconnect(
                    reason,
                    provider,
                    model,
                    &mut hooks,
                    &mut logger,
                    &mut |r, d| {
                        emit(
                            &state,
                            "disconnect",
                            json!({"reason":r,"duration":d as i64}),
                        )
                    },
                );
            }
            "complete" => ctrl.handle_complete(&mut hooks),
            "abort" => ctrl.abort(),
            "error" => {
                let error = StreamError {
                    name: op["name"].as_str().unwrap_or("Error").into(),
                    message: op["message"].as_str().unwrap_or("failure").into(),
                    stack: op["stack"].as_str().map(str::to_owned),
                };
                ctrl.handle_error(
                    &error,
                    provider,
                    model,
                    "f6",
                    &mut hooks,
                    &mut logger,
                    &mut |e| {
                        emit(
                            &state,
                            "error-callback",
                            json!({"name":e.name,"message":e.message}),
                        )
                    },
                );
            }
            "advance" => {
                let end = state.borrow().now + op["ms"].as_f64().unwrap_or(0.0);
                loop {
                    let next = {
                        let s = state.borrow();
                        s.timers
                            .iter()
                            .filter(|t| t.active && t.due <= end)
                            .min_by(|a, b| a.due.total_cmp(&b.due).then(a.id.cmp(&b.id)))
                            .cloned()
                    };
                    let Some(t) = next else { break };
                    {
                        let mut s = state.borrow_mut();
                        s.now = t.due;
                        if let Some(x) = s.timers.iter_mut().find(|x| x.id == t.id) {
                            x.active = false;
                        }
                        s.rows.push(json!({"ev":"timer-fire","id":t.id}));
                    }
                    ctrl.fire_disconnect_abort();
                    if signal.aborted() && !was_aborted {
                        let now = state.borrow().now as i64;
                        emit(&state, "signal-abort", json!({"at":now}));
                        was_aborted = true;
                    }
                }
                state.borrow_mut().now = end;
            }
            _ => {}
        }
        if signal.aborted() && !was_aborted {
            let now = state.borrow().now as i64;
            emit(&state, "signal-abort", json!({"at":now}));
            was_aborted = true;
        }
    }
    emit(
        &state,
        "snapshot",
        json!({"connected":ctrl.is_connected(),"aborted":signal.aborted(),"startTime":ctrl.start_time() as i64}),
    );
    let text = state
        .borrow()
        .rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(&args[2], text)?;
    Ok(())
}
