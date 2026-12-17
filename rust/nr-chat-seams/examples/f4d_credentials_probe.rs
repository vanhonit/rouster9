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
    // Pin the open-sse service clock the way the harness freezes Node's `Date`: the shared
    // model-lock ports read RUST_ANYTHING_NOW_MS for their `Date.now()`, while the db layer
    // gets the same FakeClock instant.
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
            app_version: "f4d-credentials-probe".into(),
            utc_offset_secs: 0,
            recorder: None,
        },
    )
    .map_err(|e| e.to_string())?;
    let text = fs::read_to_string(corpus).map_err(|e| e.to_string())?;
    let mut db = RealDb { ctx: driver.ctx() };
    let mut out = String::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let call: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let result = nr_chat_seams::get_provider_credentials(
            &mut db,
            call["provider"].as_str().unwrap_or(""),
            call.get("exclude"),
            call.get("model").and_then(Value::as_str),
            &call["options"],
            now_ms,
        );
        let row = match result {
            Ok(value) => json!({"id": call["id"], "ok": value}),
            Err(err) => json!({"id": call["id"], "err": err}),
        };
        out.push_str(&serde_json::to_string(&row).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    fs::write(answers, out).map_err(|e| e.to_string())?;
    Ok(())
}
