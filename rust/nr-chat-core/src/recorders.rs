use crate::seams::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Trace(pub Arc<Mutex<Vec<Value>>>);
impl Trace {
    pub fn push(&self, row: Value) {
        self.0.lock().expect("trace lock").push(row);
    }
}
impl RequestTrace for Trace {
    fn record(&mut self, level: &str, args: Value) {
        self.push(json!({"ev":"rlog","level":level,"args":args}));
    }
}
/// The one builder of `{"ev":"usage","fn",args}` rows: a slice-2a shape change is a
/// one-line edit here.
fn usage_row(rows: &mut Vec<Value>, kind: &str, args: Value) {
    rows.push(json!({"ev":"usage","fn":kind,"args":args}));
}

/// `pending#N`, numbered by first appearance over the STARTED rows only: the Node fake
/// (f3-loader.mjs) numbers `pending#` on each call whose 4th argument is `true`.
fn next_pending_id(rows: &[Value]) -> u64 {
    rows.iter()
        .filter(|row| {
            row.get("fn").and_then(Value::as_str) == Some("trackPendingRequest")
                && row.get("args").and_then(|args| args.get(3)) == Some(&Value::Bool(true))
        })
        .count() as u64
        + 1
}

impl UsageStore for Trace {
    fn track_pending(&mut self, args: Value) -> Option<PendingHandle> {
        let mut rows = self.0.lock().expect("trace lock");
        let started = args.get(3) == Some(&Value::Bool(true));
        let id = next_pending_id(&rows);
        usage_row(&mut rows, "trackPendingRequest", args);
        // usageRepo.js:169-177: a legacy (non-started) call finishes the group's first
        // request and returns undefined; only a started call returns the handle.
        started.then_some(PendingHandle { id })
    }
    fn pending_finish(&mut self, id: u64, failed: bool) {
        let mut rows = self.0.lock().expect("trace lock");
        // The f3-loader fake's shape: `{ev, fn, id, failed}` as top-level keys.
        rows.push(
            json!({"ev":"usage","fn":"pendingFinish","id":format!("pending#{id}"),"failed":failed}),
        );
    }
    fn pending_touch(&mut self, id: u64) {
        let mut rows = self.0.lock().expect("trace lock");
        rows.push(json!({"ev":"usage","fn":"pendingTouch","id":format!("pending#{id}")}));
    }
    fn append_request_log(&mut self, args: Value) {
        let mut rows = self.0.lock().expect("trace lock");
        usage_row(&mut rows, "appendRequestLog", args);
    }
    fn save_request_detail(&mut self, args: Value) {
        let mut rows = self.0.lock().expect("trace lock");
        usage_row(&mut rows, "saveRequestDetail", args);
    }
    fn save_request_usage(&mut self, args: Value) {
        let mut rows = self.0.lock().expect("trace lock");
        usage_row(&mut rows, "saveRequestUsage", args);
    }
    fn save_usage_stats(&mut self, args: Value) {
        let mut rows = self.0.lock().expect("trace lock");
        usage_row(&mut rows, "saveUsageStats", args);
    }
}
impl StreamSink for Trace {
    fn write(&mut self, data: String) {
        self.push(json!({"ev":"sink","op":"write","data":data}));
    }
    fn close(&mut self) {
        self.push(json!({"ev":"sink","op":"close"}));
    }
    fn error(&mut self, data: String) {
        self.push(json!({"ev":"sink","op":"error","data":data}));
    }
}
pub struct HooksState {
    pub now: f64,
    pub rng: u32,
    pub next_timer: u64,
    pub trace: Trace,
}
impl Hooks for HooksState {
    fn now_ms(&mut self) -> f64 {
        self.now += 1.0;
        self.now
    }
    fn random(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x6D2B79F5);
        let state = self.rng;
        let mut t = (state ^ (state >> 15)).wrapping_mul(state | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (t ^ (t >> 14)) as f64 / 4294967296.0
    }
    fn uuid(&mut self) -> String {
        let mut b = [0u8; 16];
        for x in &mut b {
            *x = (self.random() * 256.0).floor() as u8;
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
    fn set_timer(&mut self, d: f64) -> u64 {
        let id = self.next_timer;
        self.next_timer += 1;
        // The Node timer shim (f2-shared.mjs:114) records the delay under `ms`.
        self.trace
            .push(json!({"ev":"timer","op":"set","id":id,"ms":d}));
        id
    }
    fn clear_timer(&mut self, id: u64) {
        self.trace.push(json!({"ev":"timer","op":"clear","id":id}));
    }
}
pub struct Refresh {
    pub scenario: Value,
    pub trace: Trace,
}
impl CredentialRefresher for Refresh {
    fn refresh_with_retry(
        &mut self,
        _: &mut dyn FnMut() -> Option<Value>,
        _: &mut dyn FnMut(f64),
    ) -> Option<Value> {
        let step = self
            .scenario
            .get_mut("refreshSteps")
            .and_then(Value::as_array_mut)
            .and_then(|s| (!s.is_empty()).then(|| s.remove(0)));
        self.trace
            .push(json!({"ev":"refresh","step":step.clone().unwrap_or(Value::Null)}));
        step.and_then(|v| v.get("credentials").cloned())
    }
}
pub struct Savers;
impl SaverClients for Savers {}

pub struct NoCallbacks;
impl Callbacks for NoCallbacks {
    fn on_request_success(&mut self, _credentials: &Value) {}
    fn on_credentials_refreshed(&mut self, _new_credentials: &Value) {}
    fn on_disconnect(&mut self) {}
}

pub struct NoBypass;
impl BypassPolicy for NoBypass {
    fn bypass(&self) -> Option<Value> {
        None
    }
}

pub struct ScriptedExecutor {
    pub scenario: Value,
    pub trace: Trace,
    pub next_upstream: usize,
    pub provider: String,
}
impl ChatExecutor for ScriptedExecutor {
    fn execute(&mut self, args: Value) -> Result<Value, String> {
        let step = self
            .scenario
            .get("upstream")
            .and_then(Value::as_array)
            .and_then(|s| s.get(self.next_upstream))
            .cloned();
        self.next_upstream += 1;
        let step = step.unwrap_or_else(|| json!({}));
        let url = step
            .get("url")
            .cloned()
            .unwrap_or_else(|| json!(format!("https://offline.invalid/{}", self.provider)));
        self.trace.push(json!({"ev":"exec","provider":self.provider,"model":args.get("model").cloned().unwrap_or(nr_jsw::undefined()),"stream":args.get("stream").cloned().unwrap_or(nr_jsw::undefined()),"credentials":{"accessToken":"<placeholder>","refreshToken":"<placeholder>"},"url":url,"headers":step.get("headers").and_then(Value::as_object).map(|h| h.iter().map(|(k,v)| json!([k,v])).collect::<Vec<_>>()).unwrap_or_default(),"transformedBody":args.get("body").cloned().unwrap_or(nr_jsw::undefined()),"proxyOptions":args.get("proxyOptions").cloned().unwrap_or(nr_jsw::undefined()),"providerOverrides":args.get("providerOverrides").cloned().unwrap_or(nr_jsw::undefined())}));
        Ok(
            json!({"response":{"status":step.get("status").cloned().unwrap_or(json!(200)),"headers":step.get("headers").cloned().unwrap_or_else(|| json!({"content-type":if step.get("sse").and_then(Value::as_bool).unwrap_or(false) {"text/event-stream"} else {"application/json"}})),"body":if matches!(step.get("status").and_then(Value::as_i64), Some(204|205|304)) {Value::Null} else {step.get("chunks").and_then(Value::as_array).and_then(|c| c.first()).cloned().or_else(|| step.get("body").cloned()).unwrap_or_else(|| json!(""))},"chunks":step.get("chunks").cloned().or_else(|| Some(json!([step.get("body").cloned().unwrap_or_else(|| json!(""))]))).unwrap_or_else(|| json!([]))},"url":url,"headers":step.get("headers").cloned().unwrap_or_else(|| json!({})),"transformedBody":args.get("body").cloned().unwrap_or(nr_jsw::undefined()),"responseFormat":step.get("responseFormat").cloned().unwrap_or(nr_jsw::undefined())}),
        )
    }
    fn no_auth(&self) -> bool {
        self.scenario
            .get("call")
            .and_then(|c| c.get("noAuth"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
    fn refresh_credentials(&mut self) -> Option<Value> {
        self.scenario.get("refreshCredentials").cloned()
    }
}

pub fn encode_row(value: &Value) -> String {
    fn idx(k: &str) -> bool {
        if k.is_empty() || (k.len() > 1 && k.starts_with('0')) {
            return false;
        }
        let Ok(i) = k.parse::<u64>() else {
            return false;
        };
        i < 4_294_967_295 && i.to_string() == k
    }
    fn w(v: &Value, o: &mut String) {
        if nr_jsw::is_undefined(v) {
            o.push_str("{\"$undefined\":true}");
            return;
        }
        match v {
            Value::Null => o.push_str("null"),
            Value::Bool(x) => o.push_str(if *x { "true" } else { "false" }),
            Value::Number(x) => o.push_str(&nr_jsw::stringify(&Value::Number(x.clone()))),
            Value::String(x) => o.push_str(&serde_json::to_string(x).expect("string")),
            Value::Array(a) => {
                o.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        o.push(',')
                    }
                    w(x, o)
                }
                o.push(']')
            }
            Value::Object(m) => {
                o.push('{');
                let mut ks: Vec<&str> = m.keys().map(String::as_str).collect();
                ks.sort_by_key(|k| {
                    if idx(k) {
                        k.parse::<u64>().unwrap_or(u64::MAX)
                    } else {
                        u64::MAX
                    }
                });
                for (i, k) in ks.iter().enumerate() {
                    if i > 0 {
                        o.push(',')
                    }
                    o.push_str(&serde_json::to_string(k).expect("key"));
                    o.push(':');
                    w(&m[*k], o)
                }
                o.push('}')
            }
        }
    }
    let mut o = String::new();
    w(value, &mut o);
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_executor_matches_response_from_step_defaults() {
        let trace = Trace(Arc::new(Mutex::new(Vec::new())));
        let mut executor = ScriptedExecutor {
            scenario: json!({"upstream":[{"body":"body"},{"sse":true,"chunks":["one","two"]},{"status":204}]}),
            trace,
            next_upstream: 0,
            provider: "provider".into(),
        };
        let args = json!({"model":"model","body":{}});
        let first = executor.execute(args.clone()).unwrap();
        assert_eq!(
            first["response"]["headers"],
            json!({"content-type":"application/json"})
        );
        assert_eq!(first["response"]["body"], "body");
        assert_eq!(first["response"]["chunks"], json!(["body"]));
        let second = executor.execute(args.clone()).unwrap();
        assert_eq!(
            second["response"]["headers"],
            json!({"content-type":"text/event-stream"})
        );
        assert_eq!(second["response"]["body"], "one");
        assert_eq!(second["response"]["chunks"], json!(["one", "two"]));
        let third = executor.execute(args).unwrap();
        assert_eq!(third["response"]["status"], 204);
        assert_eq!(third["response"]["body"], Value::Null);
    }
}
