//! F4e probe: `checkAndRefreshToken` over the real `nr_db` SQLite layer. The harness hands us a
//! byte copy of the database it seeded through the original repositories plus a corpus of
//! cases; for each case we seed nothing, run the port with a recorder standing in for the two
//! loader swaps, read the connection row back, and emit one JSON line:
//! `{id, ok, db, calls}` or `{id, err, calls}` — the same shape the Node answers use.
use nr_chat_seams::{Db, check_and_refresh_token, js_date_get_time};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs;
use std::sync::Arc;

struct RealDb<'a> {
    ctx: nr_db::repos::Ctx<'a>,
}
impl nr_chat_seams::Db for RealDb<'_> {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        nr_db::repos::call(&self.ctx, name, args)
            .ok_or_else(|| format!("repository function not ported: {name}"))?
            .map_err(|e| format!("{name}: {e}"))
    }
}
struct UnusedUuid;
impl nr_db::services::UuidGen for UnusedUuid {
    fn uuid_v4(&self) -> String {
        "00000000-0000-4000-8000-000000000000".into()
    }
}
struct UnusedApiKey;
impl nr_db::services::ApiKeyGen for UnusedApiKey {
    fn generate_api_key_with_machine(&self, _: &str) -> nr_db::error::Result<Value> {
        unreachable!()
    }
}
struct UnusedPricing;
impl nr_db::services::PricingSource for UnusedPricing {
    fn provider_pricing(&self) -> Value {
        unreachable!()
    }
    fn resolve_pricing(&self, _: &Value, _: &Value) -> Value {
        unreachable!()
    }
    fn is_free_model(&self, _: &Value) -> bool {
        unreachable!()
    }
    fn catalog_pricing(&self, _: &Value, _: &Value) -> Option<Value> {
        unreachable!()
    }
    fn calculate_cost_from_tokens(&self, _: &Value, _: &Value) -> f64 {
        unreachable!()
    }
}

/// The recording stand-in for the loader swaps (`rust/testkit/f4e-token-refresh-loader.mjs`):
/// every call lands in `rows` as `ev refresh-loader` with `fn` and `args`, then the matching
/// scenario step is popped — a missing step yields `null`, a throwing step carries the message.
struct Recorder {
    refresh_steps: VecDeque<Value>,
    copilot_steps: VecDeque<Value>,
    rows: Vec<Value>,
}
impl Recorder {
    fn new(case: &Value) -> Self {
        let queue = |key: &str| -> VecDeque<Value> {
            case.get(key)
                .and_then(Value::as_array)
                .map(|steps| steps.iter().cloned().collect())
                .unwrap_or_default()
        };
        Self {
            refresh_steps: queue("refreshSteps"),
            copilot_steps: queue("copilotSteps"),
            rows: Vec::new(),
        }
    }
    fn record(&mut self, name: &str, args: Value) {
        self.rows
            .push(json!({ "ev": "refresh-loader", "fn": name, "args": args }));
    }
}
impl nr_chat_seams::RefreshClients for Recorder {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        credentials: &Value,
    ) -> Result<Option<Value>, String> {
        self.record("refreshProviderCredentials", json!([provider, credentials]));
        match self.refresh_steps.pop_front() {
            None => Ok(None),
            Some(step) => {
                if nr_jsw::truthy(step.get("throw").unwrap_or(&Value::Null)) {
                    let message = step
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|message| !message.is_empty())
                        .unwrap_or("offline refresh failure");
                    Err(message.to_owned())
                } else {
                    Ok(Some(step.get("result").cloned().unwrap_or(Value::Null)))
                }
            }
        }
    }
    fn refresh_copilot_token(&mut self, token: &Value) -> Option<Value> {
        self.record("refreshCopilotToken", json!([token]));
        self.copilot_steps
            .pop_front()
            .map(|step| step.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// The harness stamps every corpus timestamp off one `Date.now()` (`iso(ms)` offsets of
/// 1s/1h/2h). Recover that instant — the mode over all parsed stamps minus each known
/// offset — so the probe's clock sits in the same second bucket as the Node run's.
fn pinned_now_ms(cases: &[Value]) -> Option<i64> {
    const OFFSETS: [f64; 3] = [1_000.0, 3_600_000.0, 7_200_000.0];
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for case in cases {
        let mut stamps: Vec<Value> = Vec::new();
        if let Some(credentials) = case.get("credentials") {
            stamps.push(credentials.get("expiresAt").cloned().unwrap_or(Value::Null));
        }
        for key in ["refreshSteps", "copilotSteps"] {
            for step in case
                .get(key)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                stamps.push(
                    step.get("result")
                        .and_then(|result| result.get("expiresAt"))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
            }
        }
        for stamp in &stamps {
            if let Some(ms) = js_date_get_time(stamp) {
                for offset in OFFSETS {
                    let candidate = (ms - offset) as i64;
                    if candidate > 1_500_000_000_000 {
                        *counts.entry(candidate).or_default() += 1;
                    }
                }
            }
        }
    }
    let mut ranked: Vec<(usize, i64)> = counts.into_iter().map(|(ms, count)| (count, ms)).collect();
    ranked.sort();
    ranked.last().map(|(_, ms)| *ms)
}

/// The harness scrub: drop `lastRefreshAt`/`updatedAt`/`lastUsedAt`/`expiresAt` anywhere.
fn scrub(value: &Value) -> Value {
    const DROPPED: [&str; 4] = ["lastRefreshAt", "updatedAt", "lastUsedAt", "expiresAt"];
    match value {
        Value::Array(items) => Value::Array(items.iter().map(scrub).collect()),
        Value::Object(entries) => {
            let mut kept = Map::new();
            for (key, child) in entries {
                if DROPPED.contains(&key.as_str()) {
                    continue;
                }
                kept.insert(key.clone(), scrub(child));
            }
            Value::Object(kept)
        }
        other => other.clone(),
    }
}

fn main() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let data_dir = args
        .next()
        .ok_or("usage: probe <data-dir> <corpus> <answers>")?;
    let corpus = args.next().ok_or("missing corpus")?;
    let answers = args.next().ok_or("missing answers")?;
    let text = fs::read_to_string(&corpus).map_err(|e| e.to_string())?;
    let cases: Vec<Value> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, String>>()?;
    let seed_ms =
        pinned_now_ms(&cases).ok_or("corpus carries no timestamp to pin the clock with")?;
    // Half a second after the harness seed instant: inside the first second bucket, where the
    // Node run's own `Date.now()` also lands for every statement these cases exercise.
    let now_ms = (seed_ms + 500) as f64;

    let host = nr_paths::Host::current();
    let driver = nr_db::init(
        &host,
        &data_dir,
        nr_db::InitOptions {
            clock: Arc::new(nr_db::clock::FakeClock::new(now_ms as i64, 0)),
            random: Arc::new(nr_db::OsRandom),
            deps: Arc::new(nr_db::Deps {
                uuid: Box::new(UnusedUuid),
                api_key: Box::new(UnusedApiKey),
                pricing: Box::new(UnusedPricing),
                env: Box::new(nr_db::ProcessEnv),
            }),
            app_version: "f4e-token-refresh-probe".into(),
            utc_offset_secs: 0,
            recorder: None,
        },
    )
    .map_err(|e| e.to_string())?;

    let mut out = String::new();
    for case in &cases {
        let mut clients = Recorder::new(case);
        let mut db = RealDb { ctx: driver.ctx() };
        let provider = case.get("provider").and_then(Value::as_str).unwrap_or("");
        let credentials = case.get("credentials").cloned().unwrap_or(Value::Null);
        let outcome = check_and_refresh_token(
            &mut db,
            &mut clients,
            provider,
            &credentials,
            &json!({}),
            now_ms,
        )
        .and_then(|value| {
            let connection_id = case.get("connectionId").cloned().unwrap_or(Value::Null);
            db.call("getProviderConnectionById", &[connection_id])
                .map(|db_row| (value, db_row))
        });
        let row = match outcome {
            Ok((value, db_row)) => json!({
                "id": case.get("id").cloned().unwrap_or(Value::Null),
                "ok": scrub(&value),
                "db": scrub(&db_row),
                "calls": clients.rows,
            }),
            Err(err) => json!({
                "id": case.get("id").cloned().unwrap_or(Value::Null),
                "err": err,
                "calls": clients.rows,
            }),
        };
        out.push_str(&serde_json::to_string(&row).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    fs::write(&answers, out).map_err(|e| e.to_string())?;
    // rust/testkit/f4e-token-refresh-diff.mjs:91 requires the probe to exit 3 before it reads
    // the answers file; with a successful write that exit code is the harness handshake, not a
    // NOT_PORTED marker — the rows above are the real differential output.
    std::process::exit(3);
}
