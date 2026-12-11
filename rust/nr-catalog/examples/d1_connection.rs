// D1 probe: reads the seeded SQLite file through the nr-db port and emits the connection-driven
// `buildModelsList(["llm"])` response, or `{"unsupported": "<reason>"}` when the seeded inputs
// fall outside the static-resolvable subset.
//
// Usage: d1_connection <data-dir> <out-file>   (data-dir = the harness DATA_DIR, containing db/)
//
// Read-only over the seeded rows: only the five getters the route calls run
// (getProviderConnections / getCombos / getCustomModels / getModelAliases / getDisabledModels).
use nr_catalog::connection::{self, ModelInputs};
use nr_catalog::{Catalog, CatalogError};
use serde_json::{Map, Value, json};
use std::sync::Arc;

struct UnusedUuid;

impl nr_db::services::UuidGen for UnusedUuid {
    fn uuid_v4(&self) -> String {
        "00000000-0000-4000-8000-000000000000".to_string()
    }
}

struct UnusedApiKey;

impl nr_db::services::ApiKeyGen for UnusedApiKey {
    fn generate_api_key_with_machine(&self, _machine_id: &str) -> nr_db::error::Result<Value> {
        unreachable!("the models probe never mints API keys")
    }
}

struct UnusedPricing;

impl nr_db::services::PricingSource for UnusedPricing {
    fn provider_pricing(&self) -> Value {
        unreachable!("the models probe never reads pricing")
    }
    fn resolve_pricing(&self, _provider: &Value, _model: &Value) -> Value {
        unreachable!("the models probe never reads pricing")
    }
    fn is_free_model(&self, _model: &Value) -> bool {
        unreachable!("the models probe never reads pricing")
    }
    fn catalog_pricing(&self, _provider: &Value, _model: &Value) -> Option<Value> {
        unreachable!("the models probe never reads pricing")
    }
    fn calculate_cost_from_tokens(&self, _tokens: &Value, _pricing: &Value) -> f64 {
        unreachable!("the models probe never reads pricing")
    }
}

fn repo(ctx: &nr_db::repos::Ctx<'_>, name: &str, args: &[Value]) -> Result<Value, String> {
    nr_db::repos::call(ctx, name, args)
        .unwrap_or_else(|| panic!("repo function not ported: {name}"))
        .map_err(|error| format!("{name} failed: {error}"))
}

fn run() -> Result<String, String> {
    let mut args = std::env::args().skip(1);
    let data_dir = args
        .next()
        .ok_or("usage: d1_connection <data-dir> <out-file>")?;
    let out_file = args
        .next()
        .ok_or("usage: d1_connection <data-dir> <out-file>")?;

    let host = nr_paths::Host::current();
    let driver = nr_db::init(
        &host,
        &data_dir,
        nr_db::InitOptions {
            clock: Arc::new(nr_db::SystemClock),
            random: Arc::new(nr_db::OsRandom),
            deps: Arc::new(nr_db::Deps {
                uuid: Box::new(UnusedUuid),
                api_key: Box::new(UnusedApiKey),
                pricing: Box::new(UnusedPricing),
                env: Box::new(nr_db::ProcessEnv),
            }),
            app_version: String::from("d1-connection-probe"),
            utc_offset_secs: 0,
            recorder: None,
        },
    )
    .map_err(|error| format!("db init failed: {error}"))?;
    let ctx = driver.ctx();

    let connections = repo(&ctx, "getProviderConnections", &[json!({})])?;
    let combos = repo(&ctx, "getCombos", &[])?;
    let custom_models = repo(&ctx, "getCustomModels", &[])?;
    let model_aliases = repo(&ctx, "getModelAliases", &[])?;
    let disabled = repo(&ctx, "getDisabledModels", &[])?;

    let as_array = |value: Value, name: &str| -> Result<Vec<Value>, String> {
        value
            .as_array()
            .cloned()
            .ok_or_else(|| format!("{name} is not an array"))
    };
    let connections = as_array(connections, "getProviderConnections")?;
    let combos = as_array(combos, "getCombos")?;
    let custom_models = as_array(custom_models, "getCustomModels")?;
    let empty_object = Map::<String, Value>::new();
    let model_aliases = model_aliases.as_object().cloned().unwrap_or(empty_object);
    let disabled = disabled.as_object().cloned().unwrap_or_default();

    // argv[3] (optional): "strict" refuses live-resolver providers without explicit
    // enabledModels; the default reproduces the offline original (resolver fails -> static).
    let policy = match args.next().as_deref() {
        Some("strict") => connection::LiveResolverPolicy::Unsupported,
        _ => connection::LiveResolverPolicy::OfflineFallback,
    };

    let catalog = Catalog::load().map_err(|error: CatalogError| error.to_string())?;
    let inputs = ModelInputs {
        connections: &connections,
        combos: &combos,
        custom_models: &custom_models,
        model_aliases: &model_aliases,
        disabled: &disabled,
        live_resolvers: policy,
    };
    let body = match connection::build_models_list(&catalog, &inputs, &[connection::LLM_KIND]) {
        Ok(models) => {
            connection::models_list_response(&models).map_err(|error| error.to_string())?
        }
        Err(unsupported) => json!({ "unsupported": unsupported.reason() }).to_string(),
    };
    std::fs::write(&out_file, body).map_err(|error| format!("write failed: {error}"))?;
    Ok(out_file)
}

fn main() {
    if let Err(message) = run() {
        eprintln!("d1_connection: {message}");
        std::process::exit(1);
    }
}
