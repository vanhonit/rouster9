use nr_chat_seams::{
    Db, enforce_key_access, extract_api_key, extract_client_api_key, get_combo_models,
    get_key_access_context, get_model_info, get_settings, is_valid_api_key, resolve_provider_id,
};
use serde_json::{Value, json};
use std::sync::Arc;

struct Uuid;
impl nr_db::services::UuidGen for Uuid {
    fn uuid_v4(&self) -> String {
        "f4b00000-0000-4000-8000-000000000000".into()
    }
}
struct Api;
impl nr_db::services::ApiKeyGen for Api {
    fn generate_api_key_with_machine(&self, _: &str) -> nr_db::error::Result<Value> {
        unreachable!()
    }
}
struct Pricing;
impl nr_db::services::PricingSource for Pricing {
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
struct DriverDb<'a> {
    ctx: nr_db::repos::Ctx<'a>,
}
impl Db for DriverDb<'_> {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        nr_db::repos::call(&self.ctx, name, args)
            .ok_or_else(|| format!("repo function not ported: {name}"))?
            .map_err(|e| e.to_string())
    }
}
fn run_call(db: &mut DriverDb<'_>, call: &Value) -> Result<Value, String> {
    let name = call["name"].as_str().ok_or("missing name")?;
    let a = &call["args"];
    match name {
        "getSettings" => get_settings(db),
        "extractApiKey" => Ok(extract_api_key(&a[0]).map_or(Value::Null, Value::String)),
        "isValidApiKey" => is_valid_api_key(db, a[0].as_str()),
        "extractClientApiKey" => Ok(extract_client_api_key(&a[0], a[1].as_str().unwrap_or(""))
            .map_or(Value::Null, Value::String)),
        "keyAccess" => {
            let mut ctx = get_key_access_context(db, &a[0], a[1].as_str().unwrap_or(""), 0)?;
            match enforce_key_access(db, ctx.as_mut(), &a[2])? {
                Some(d) => Ok(json!({"status":d.status,"message":d.message,"warn":d.warn})),
                None => Ok(Value::Null),
            }
        }
        "getModelInfo" => get_model_info(db, a[0].as_str().unwrap_or("")),
        "getComboModels" => {
            get_combo_models(db, a[0].as_str().unwrap_or("")).map(|v| v.unwrap_or(Value::Null))
        }
        "resolveProviderId" => Ok(Value::String(resolve_provider_id(
            a[0].as_str().unwrap_or(""),
        ))),
        _ => Err(format!("unknown function: {name}")),
    }
}
fn main() -> Result<(), String> {
    let mut it = std::env::args().skip(1);
    let dir = it
        .next()
        .ok_or("usage: probe <data-dir> <corpus> <answers>")?;
    let corpus = it.next().ok_or("missing corpus")?;
    let out = it.next().ok_or("missing answers")?;
    let host = nr_paths::Host::current();
    let driver = nr_db::init(
        &host,
        &dir,
        nr_db::InitOptions {
            clock: Arc::new(nr_db::SystemClock),
            random: Arc::new(nr_db::OsRandom),
            deps: Arc::new(nr_db::Deps {
                uuid: Box::new(Uuid),
                api_key: Box::new(Api),
                pricing: Box::new(Pricing),
                env: Box::new(nr_db::ProcessEnv),
            }),
            app_version: "f4b".into(),
            utc_offset_secs: 0,
            recorder: None,
        },
    )
    .map_err(|e| e.to_string())?;
    let ctx = driver.ctx();
    let text = std::fs::read_to_string(corpus).map_err(|e| e.to_string())?;
    let mut db = DriverDb { ctx };
    let mut lines = String::new();
    for line in text.lines().filter(|x| !x.is_empty()) {
        let c: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let ans = match run_call(&mut db, &c) {
            Ok(v) => json!({"id":c["id"],"ok":v}),
            Err(e) => json!({"id":c["id"],"err":e}),
        };
        lines.push_str(&serde_json::to_string(&ans).map_err(|e| e.to_string())?);
        lines.push('\n');
    }
    std::fs::write(out, lines).map_err(|e| e.to_string())?;
    Ok(())
}
