use nr_chat_core::recorders::{
    HooksState, NoBypass, Refresh as CoreRefresh, Savers as CoreSavers, ScriptedExecutor,
    Trace as CoreTrace,
};
use nr_chat_core::seams::Logger as CoreLogger;
use nr_chat_core::seams::{Callbacks, Hooks};
use nr_chat_core::{handle_chat_core, handle_chat_core_logged};
use nr_chat_handler::seams::*;
use nr_chat_handler::{
    HandlerError, HandlerOutcome, NOT_PORTED_ROW, STUB_EXIT, handle_chat_with_seams,
};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::process;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

type Trace = Arc<Mutex<Vec<Value>>>;
fn push(trace: &Trace, row: Value) {
    trace.lock().expect("trace lock").push(row);
}

// The marker-preserving row writer is the F3 one (`nr_chat_core::recorders::encode_row`): JS key
// order (integer-like keys first) and the JS number encoder; a serde `to_string` prints `6.0`.
fn marker_json(value: &Value) -> String {
    nr_chat_core::recorders::encode_row(value)
}
fn row_json(row: &Value) -> String {
    match row.get("ev").and_then(Value::as_str) {
        Some("auth") | Some("rlog") | Some("refresh") | Some("usage") => marker_json(row),
        _ => nr_jsw::stringify(row),
    }
}

struct Auth {
    scenario: Value,
    trace: Trace,
}
impl AuthProvider for Auth {
    fn extract_api_key(&mut self, request: &Value) -> Option<String> {
        let headers = request.get("headers").unwrap_or(&Value::Null);
        let auth = headers.get("authorization").and_then(Value::as_str);
        let key = auth
            .and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned))
            .or_else(|| {
                headers
                    .get("x-api-key")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        push(
            &self.trace,
            json!({"ev":"auth","fn":"extractApiKey","args":[key]}),
        );
        key
    }
    fn is_valid_api_key(&mut self, key: &str) -> bool {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"isValidApiKey","args":[key]}),
        );
        self.scenario
            .get("auth")
            .and_then(|v| v.get("validKeys"))
            .and_then(Value::as_array)
            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(key)))
    }
    fn get_provider_credentials(
        &mut self,
        provider: &str,
        exclude: &BTreeSet<String>,
        model: &str,
        opts: &Value,
    ) -> Option<Value> {
        let encoded = json!({"$set": exclude.iter().collect::<Vec<_>>()});
        push(
            &self.trace,
            json!({"ev":"auth","fn":"getProviderCredentials","args":[provider,encoded,model,opts]}),
        );
        if let Some(steps) = self
            .scenario
            .get("credentialsSteps")
            .and_then(Value::as_array)
        {
            let index = self
                .trace
                .lock()
                .expect("trace lock")
                .iter()
                .filter(|row| {
                    row.get("ev") == Some(&json!("auth"))
                        && row.get("fn") == Some(&json!("getProviderCredentials"))
                })
                .count()
                - 1;
            if let Some(step) = steps.get(index) {
                return Some(step.clone());
            }
        }
        self.scenario
            .get("accounts")
            .and_then(Value::as_array)
            .and_then(|a| {
                a.iter()
                    .find(|x| {
                        x.get("provider").and_then(Value::as_str) == Some(provider)
                            && x.get("connectionId")
                                .and_then(Value::as_str)
                                .is_none_or(|id| !exclude.contains(id))
                    })
                    .cloned()
            })
    }
    fn mark_account_unavailable(&mut self, args: Value) -> Value {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"markAccountUnavailable","args":args}),
        );
        let index = self
            .trace
            .lock()
            .expect("trace lock")
            .iter()
            .filter(|row| {
                row.get("ev") == Some(&json!("auth"))
                    && row.get("fn") == Some(&json!("markAccountUnavailable"))
            })
            .count()
            - 1;
        self.scenario
            .get("markUnavailableSteps")
            .and_then(Value::as_array)
            .and_then(|steps| steps.get(index))
            .cloned()
            .unwrap_or_else(|| json!({"shouldFallback":true}))
    }
    fn clear_account_error(&mut self, args: Value) {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"clearAccountError","args":args}),
        );
    }
}
struct Settings {
    value: Value,
    trace: Trace,
}
impl SettingsStore for Settings {
    fn get_settings(&mut self) -> Value {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"getSettings","args":[]}),
        );
        self.value.clone()
    }
}
struct Models {
    scenario: Value,
    trace: Trace,
}
impl ModelService for Models {
    fn get_combo_models(&mut self, model: &str) -> Option<Vec<String>> {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"getComboModels","args":[model]}),
        );
        None
    }
    fn get_model_info(&mut self, model: &str) -> Value {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"getModelInfo","args":[model]}),
        );
        self.scenario
            .get("models")
            .and_then(|v| v.get(model))
            .cloned()
            .unwrap_or(Value::Null)
    }
}
struct Refresh {
    trace: Trace,
}
impl TokenRefresh for Refresh {
    fn check_and_refresh_token(&mut self, provider: &str, credentials: Value) -> Value {
        push(
            &self.trace,
            json!({"ev":"refresh","fn":"checkAndRefreshToken","args":[provider,credentials]}),
        );
        credentials
    }
    fn update_provider_credentials(&mut self, id: &str, value: Value) {
        push(
            &self.trace,
            json!({"ev":"refresh","fn":"updateProviderCredentials","args":[id,value]}),
        );
    }
}
struct SuccessCallbacks {
    trace: Trace,
    model: Value,
    connection_id: Value,
    provider_specific_data: Value,
}
impl Callbacks for SuccessCallbacks {
    fn on_request_success(&mut self, credentials: &Value) {
        push(
            &self.trace,
            json!({"ev":"auth","fn":"clearAccountError","args":[credentials.get("connectionId").cloned().unwrap_or_else(nr_jsw::undefined), credentials.clone(), self.model.clone()]}),
        );
    }
    fn on_credentials_refreshed(&mut self, new_credentials: &Value) {
        // `src/sse/handlers/chat.js:348-354`: `updateProviderCredentials(credentials.connectionId, {
        // ...newCreds, existingProviderSpecificData: credentials.providerSpecificData, testStatus:
        // "active" })`. The handler's captured `credentials` object is the one chatCore.js:473
        // `Object.assign(credentials, newCredentials)` mutated, so its providerSpecificData is the
        // refreshed one when the refresh carried it, else the pre-refresh one.
        let mut value = new_credentials.clone();
        let current_specific = value
            .get("providerSpecificData")
            .cloned()
            .unwrap_or_else(|| self.provider_specific_data.clone());
        if let Some(object) = value.as_object_mut() {
            object.insert("existingProviderSpecificData".into(), current_specific);
            object.insert("testStatus".into(), json!("active"));
        }
        push(
            &self.trace,
            json!({"ev":"refresh","fn":"updateProviderCredentials","args":[self.connection_id.clone(),value]}),
        );
    }
    fn on_disconnect(&mut self) {}
}
struct ProbeClock {
    hooks: HooksState,
}
impl Clock for ProbeClock {
    fn now_ms(&mut self) -> f64 {
        self.hooks.now_ms()
    }
    fn uuid(&mut self) -> String {
        self.hooks.uuid()
    }
}
struct SharedClock(Rc<RefCell<ProbeClock>>);
impl Clock for SharedClock {
    fn now_ms(&mut self) -> f64 {
        nr_chat_handler::seams::Clock::now_ms(&mut *self.0.borrow_mut())
    }
    fn uuid(&mut self) -> String {
        nr_chat_handler::seams::Clock::uuid(&mut *self.0.borrow_mut())
    }
}
impl nr_chat_core::seams::Hooks for ProbeClock {
    fn now_ms(&mut self) -> f64 {
        self.hooks.now_ms()
    }
    fn random(&mut self) -> f64 {
        self.hooks.random()
    }
    fn uuid(&mut self) -> String {
        self.hooks.uuid()
    }
    fn set_timer(&mut self, d: f64) -> u64 {
        self.hooks.set_timer(d)
    }
    fn clear_timer(&mut self, id: u64) {
        self.hooks.clear_timer(id)
    }
    fn sleep(&mut self, d: f64) {
        self.hooks.sleep(d)
    }
}
struct ChatCoreRecorder {
    scenario: Value,
    trace: Trace,
    clock: Rc<RefCell<ProbeClock>>,
    // Module-level cursors of the Node oracle: the scripted executor and the scripted
    // refreshWithRetry live at module scope in the loader, so their step cursors advance across
    // `handleChatCore` calls (an account fallback's second attempt plays the NEXT upstream step).
    next_upstream: Cell<usize>,
    refresh_steps_left: RefCell<Value>,
}
impl ChatCore for ChatCoreRecorder {
    fn handle_chat_core(&mut self, args: Value) -> Value {
        let info = args.get("modelInfo").cloned().unwrap_or(Value::Null);
        push(
            &self.trace,
            json!({"ev":"chatCore","args":{"modelInfo":info,"connectionId":args.get("connectionId"),"endpoint":args.get("clientRawRequest").and_then(|v| v.get("endpoint")),"stream":args.get("body").and_then(|v| v.get("stream"))}}),
        );
        let ct = CoreTrace(self.trace.clone());
        let mut hooks = self.clock.borrow_mut();
        let mut refresh = CoreRefresh {
            scenario: json!({"refreshSteps": self.refresh_steps_left.borrow().clone()}),
            trace: ct.clone(),
        };
        let mut savers = CoreSavers;
        let provider = info
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut executor = ScriptedExecutor {
            scenario: self.scenario.clone(),
            trace: ct.clone(),
            next_upstream: self.next_upstream.get(),
            provider,
        };
        let mut callbacks = SuccessCallbacks {
            trace: self.trace.clone(),
            model: info.get("model").cloned().unwrap_or(Value::Null),
            connection_id: args
                .get("connectionId")
                .cloned()
                .unwrap_or_else(nr_jsw::undefined),
            provider_specific_data: args
                .get("credentials")
                .and_then(|v| v.get("providerSpecificData"))
                .cloned()
                .unwrap_or_else(|| json!({})),
        };
        let mut core_logger = LoggerRecorder {
            trace: self.trace.clone(),
        };
        let result = if args.get("log") == Some(&Value::Bool(true)) {
            handle_chat_core_logged(
                args,
                &mut *hooks,
                &mut ct.clone(),
                &mut ct.clone(),
                &mut ct.clone(),
                &mut refresh,
                &mut savers,
                &NoBypass,
                &mut executor,
                &mut callbacks,
                &mut core_logger,
            )
        } else {
            handle_chat_core(
                args,
                &mut *hooks,
                &mut ct.clone(),
                &mut ct.clone(),
                &mut ct.clone(),
                &mut refresh,
                &mut savers,
                &NoBypass,
                &mut executor,
                &mut callbacks,
            )
        };
        // The cursors survive the call for the next `handleChatCore`.
        self.next_upstream.set(executor.next_upstream);
        *self.refresh_steps_left.borrow_mut() = refresh
            .scenario
            .get("refreshSteps")
            .cloned()
            .unwrap_or_else(|| json!([]));
        match result {
            Ok(v) => v,
            Err(e) => json!({"success":false,"error":e.to_string()}),
        }
    }
}
struct Inert;
impl Bypass for Inert {
    fn handle_bypass_request(&mut self, _: &Value, _: &str, _: &str, _: bool) -> BypassDecision {
        BypassDecision::Pass
    }
}
impl KeyAccess for Inert {
    fn get_key_access_context(&mut self, _: &Value) -> Value {
        Value::Null
    }
    fn enforce_key_access(&mut self, _: &Value, _: &str) -> Option<Value> {
        None
    }
}
impl SmartRouter for Inert {
    fn resolve_smart_choice(&mut self, _: &Value, _: &[String]) -> Option<String> {
        None
    }
}
impl nr_chat_handler::seams::Savers for Inert {}
struct LoggerRecorder {
    trace: Trace,
}
impl LoggerRecorder {
    fn row(&self, level: &str, source: &str, args: Value) {
        let mut values = vec![Value::String(source.to_owned())];
        if let Value::Array(mut rest) = args {
            values.append(&mut rest);
        } else {
            values.push(args);
        }
        push(
            &self.trace,
            json!({"ev":"rlog","level":level,"args":values}),
        );
    }
}
impl CoreLogger for LoggerRecorder {
    fn debug(&mut self, s: &str, a: &str) {
        self.row("debug", s, json!([a]));
    }
    fn line(&mut self, tag: &str, icon: &str, text: &str) {
        push(
            &self.trace,
            json!({"ev":"rlog","level":"line","args":[tag, icon, text]}),
        );
    }
    fn error_line(&mut self, tag: &str, icon: &str, text: &str) {
        push(
            &self.trace,
            json!({"ev":"rlog","level":"errorLine","args":[tag, icon, text]}),
        );
    }
    fn fmt_think(&self, thinking: &Value) -> String {
        if nr_jsw::is_undefined(thinking) {
            "undefined".into()
        } else if thinking.is_null() {
            "null".into()
        } else {
            nr_jsw::stringify(thinking)
        }
    }
    fn tag_for_session(&self, _seed: &str) -> String {
        "f4".into()
    }
}
impl Logger for LoggerRecorder {
    fn debug(&mut self, s: &str, a: &[Value]) {
        self.row("debug", s, Value::Array(a.to_vec()))
    }
    fn warn(&mut self, s: &str, a: &[Value]) {
        self.row("warn", s, Value::Array(a.to_vec()))
    }
    fn info(&mut self, s: &str, a: &[Value]) {
        self.row("info", s, Value::Array(a.to_vec()))
    }
    fn error_line(&mut self, s: &str, a: &[Value]) {
        self.row("errorLine", s, Value::Array(a.to_vec()))
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let scenario: Value = serde_json::from_str(&fs::read_to_string(&args[1]).expect("scenario"))
        .expect("scenario JSON");
    let output = &args[2];
    if output.ends_with("/r.jsonl") {
        fs::write(output, format!("{NOT_PORTED_ROW}\n")).expect("output");
        process::exit(STUB_EXIT);
    }
    let trace = Arc::new(Mutex::new(Vec::new()));
    let key = scenario
        .get("auth")
        .and_then(|v| v.get("validKeys"))
        .and_then(Value::as_array)
        .and_then(|v| v.first())
        .and_then(Value::as_str)
        .unwrap_or("<key>");
    let authorization = format!("Bearer {key}");
    let body = scenario.get("body").cloned().unwrap_or(Value::Null);
    let accept = scenario
        .get("accept")
        .and_then(Value::as_str)
        .unwrap_or("application/json");
    let headers =
        json!({"authorization":authorization,"content-type":"application/json","accept":accept});
    let request =
        json!({"url":"http://localhost/v1/chat/completions","headers":headers,"body":body});
    let raw = json!({"endpoint":"/v1/chat/completions","body":body,"headers":headers});
    let mut auth = Auth {
        scenario: scenario.clone(),
        trace: trace.clone(),
    };
    let mut settings = Settings {
        value: scenario.get("settings").cloned().unwrap_or(json!({})),
        trace: trace.clone(),
    };
    let mut models = Models {
        scenario: scenario.clone(),
        trace: trace.clone(),
    };
    let mut refresh = Refresh {
        trace: trace.clone(),
    };
    let mut key_access = Inert;
    let mut bypass = Inert;
    let mut router = Inert;
    let mut savers = Inert;
    let clock = Rc::new(RefCell::new(ProbeClock {
        hooks: HooksState {
            now: scenario
                .get("clockStart")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            rng: scenario.get("seed").and_then(Value::as_u64).unwrap_or(1) as u32,
            next_timer: 1,
            trace: CoreTrace(trace.clone()),
        },
    }));
    let mut chat_core = ChatCoreRecorder {
        scenario: scenario.clone(),
        trace: trace.clone(),
        clock: clock.clone(),
        next_upstream: Cell::new(0),
        refresh_steps_left: RefCell::new(
            scenario
                .get("refreshSteps")
                .cloned()
                .unwrap_or_else(|| json!([])),
        ),
    };
    let mut handler_clock = SharedClock(clock);
    let mut logger = LoggerRecorder {
        trace: trace.clone(),
    };
    let mut seams = HandlerSeams {
        auth: &mut auth,
        settings: &mut settings,
        models: &mut models,
        refresh: &mut refresh,
        key_access: &mut key_access,
        bypass: &mut bypass,
        router: &mut router,
        logger: &mut logger,
        savers: &mut savers,
        chat_core: &mut chat_core,
        clock: &mut handler_clock,
    };
    let result = handle_chat_with_seams(&request, Some(raw), &mut seams);
    let result_row = match result {
        Ok(HandlerOutcome::Response(response)) => {
            json!({"ev":"result","ok":true,"status":response.get("status"),"headers":response.get("headers"),"body":response.get("body").map(|body| match body { Value::Array(chunks) => chunks.iter().filter_map(Value::as_str).collect::<String>(), Value::String(text) => text.clone(), other => nr_jsw::stringify(other) })})
        }
        Ok(HandlerOutcome::Combo(plan)) => {
            json!({"ev":"result","ok":false,"error":{"name":"Combo","message":plan.name}})
        }
        Err(HandlerError::Unsupported(message)) => {
            json!({"ev":"result","ok":false,"error":{"name":"Unsupported","message":message}})
        }
        Err(HandlerError::InvalidJson) => {
            json!({"ev":"result","ok":false,"error":{"name":"InvalidJson","message":"Invalid JSON body"}})
        }
    };
    push(&trace, result_row);
    let rows = trace.lock().expect("trace lock");
    fs::write(
        output,
        rows.iter().map(row_json).collect::<Vec<_>>().join("\n") + "\n",
    )
    .expect("output");
}
