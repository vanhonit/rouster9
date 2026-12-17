//! F4f probe: `markAccountUnavailable` + `clearAccountError` (src/sse/services/auth.js:269-379)
//! over the real `nr_db` SQLite layer. The harness hands us a byte copy of the data dir it
//! seeded through the original repositories (taken BEFORE Node mutated it), a corpus of cases,
//! and its frozen FAKE_NOW as the 4th argv. For each corpus step we run the port with the
//! pinned clock, capture the deterministic warn/error lines, read the connection row back, and
//! emit one RAW JSON line per case: `{id, calls: [{result, console, db}]}` — `result` null
//! where the JS function returns undefined, `db` null where the row does not exist (noauth).
//! The probe applies NO normalization: the harness normalizes `lastErrorAt`/`updatedAt` →
//! "<ISO>" on BOTH sides. The `log.warn` lines carry exactly what `console.warn` printed with
//! the `[HH:MM:SS] ` prefix stripped (logger.js formatTime() is wall clock, not contract).
use nr_chat_seams::{Db, LogSink, clear_account_error, mark_account_unavailable};
use serde_json::{Value, json};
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

/// The console stand-in: the ported statements push their warn/error lines here verbatim, in
/// order — exactly what the Node harness captures (warn post-prefix-strip, error raw).
struct Capture {
    lines: Vec<String>,
}
impl LogSink for Capture {
    fn warn(&mut self, line: &str) {
        self.lines.push(line.to_owned());
    }
    fn error(&mut self, line: &str) {
        self.lines.push(line.to_owned());
    }
}

fn main() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let data_dir = args
        .next()
        .ok_or("usage: probe <data-dir> <corpus> <answers> <now-ms>")?;
    let corpus = args.next().ok_or("missing corpus")?;
    let answers = args.next().ok_or("missing answers")?;
    let now_ms: f64 = args
        .next()
        .ok_or("missing now-ms (the harness frozen FAKE_NOW)")?
        .parse()
        .map_err(|e| format!("bad now-ms: {e}"))?;
    let text = fs::read_to_string(&corpus).map_err(|e| e.to_string())?;
    let cases: Vec<Value> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, String>>()?;
    // Pin the open-sse service clock the way the harness freezes Node's `Date`: the shared
    // ports read RUST_ANYTHING_NOW_MS for their `Date.now()` (`build_model_lock_update` needs
    // it to stamp the modelLock_* expiry), while the db layer gets the same FakeClock instant.
    unsafe { std::env::set_var("RUST_ANYTHING_NOW_MS", format!("{}", now_ms as i64)) };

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
            app_version: "f4f-account-state-probe".into(),
            utc_offset_secs: 0,
            recorder: None,
        },
    )
    .map_err(|e| e.to_string())?;

    let mut out = String::new();
    for case in &cases {
        let mut entries: Vec<Value> = Vec::new();
        let steps = case
            .get("calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for step in &steps {
            let mut sink = Capture { lines: Vec::new() };
            let mut db = RealDb { ctx: driver.ctx() };
            let connection_id = step.get("connectionId").cloned().unwrap_or(Value::Null);
            let outcome = match step.get("fn").and_then(Value::as_str) {
                Some("mark") => mark_account_unavailable(
                    &mut db,
                    &mut sink,
                    &connection_id,
                    &step.get("status").cloned().unwrap_or(Value::Null),
                    &step.get("errorText").cloned().unwrap_or(Value::Null),
                    &step.get("provider").cloned().unwrap_or(Value::Null),
                    &step.get("model").cloned().unwrap_or(Value::Null),
                    &step.get("resetsAtMs").cloned().unwrap_or(Value::Null),
                    now_ms,
                ),
                // The harness reads the row first and passes it as currentConnection, wrapped
                // as {"_connection": row} when `wrap` is set (mirrors
                // currentConnection._connection || currentConnection).
                _ => {
                    let row = db.call(
                        "getProviderConnectionById",
                        std::slice::from_ref(&connection_id),
                    )?;
                    let current = if step.get("wrap").is_some_and(nr_jsw::truthy) {
                        json!({ "_connection": row })
                    } else {
                        row
                    };
                    clear_account_error(
                        &mut db,
                        &mut sink,
                        &connection_id,
                        &current,
                        &step.get("model").cloned().unwrap_or(Value::Null),
                        now_ms,
                    )
                }
            };
            // Read the row back so the DB write-back is part of the comparison; null when the
            // row does not exist (noauth short-circuit writes nothing).
            let db_row = db
                .call(
                    "getProviderConnectionById",
                    std::slice::from_ref(&connection_id),
                )
                .unwrap_or(Value::Null);
            let entry = match outcome {
                Ok(result) => json!({ "result": result, "console": sink.lines, "db": db_row }),
                Err(err) => json!({ "err": err, "console": sink.lines, "db": db_row }),
            };
            entries.push(entry);
        }
        let row = json!({
            "id": case.get("id").cloned().unwrap_or(Value::Null),
            "calls": entries,
        });
        out.push_str(&serde_json::to_string(&row).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    fs::write(&answers, out).map_err(|e| e.to_string())?;
    // rust/testkit/f4f-account-state-diff.mjs requires exit 3 plus one answer row per corpus
    // case before it reads the answers file; with the real port that handshake carries the
    // differential output, not an error.
    std::process::exit(3);
}
