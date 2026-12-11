//! What the repositories take from code outside the DB layer. Each is a trait so the port is
//! testable before those units are ported: the app wires the real implementations when they
//! land (API keys: `src/shared/utils/apiKey.js`; pricing: `open-sse/providers/pricing.js`,
//! `catalogOverride.js`), the differential harness injects deterministic fakes.

use serde_json::Value;

use crate::error::Result;

/// `uuid` v4 (`uuidv4()` in connectionsRepo, nodesRepo, proxyPoolsRepo, apiKeysRepo, combosRepo).
pub trait UuidGen: Send + Sync {
    fn uuid_v4(&self) -> String;
}

pub struct UuidCrate;

impl UuidGen for UuidCrate {
    fn uuid_v4(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
}

/// `generateApiKeyWithMachine(machineId)` → `{ key, displayName }`
/// (src/shared/utils/apiKey.js, apiKeysRepo.js:42-43).
pub trait ApiKeyGen: Send + Sync {
    fn generate_api_key_with_machine(&self, machine_id: &str) -> Result<Value>;
}

/// `open-sse/providers/pricing.js` and `catalogOverride.js`, as pricingRepo and usageRepo use them.
pub trait PricingSource: Send + Sync {
    /// `PROVIDER_PRICING`
    fn provider_pricing(&self) -> Value;
    /// `getPricingForModel(provider, model)` of pricing.js (the static resolution). The
    /// arguments are the raw JS values the caller passed, not their property-key text.
    fn resolve_pricing(&self, provider: &Value, model: &Value) -> Value;
    /// `isFreeModel(model)`
    fn is_free_model(&self, model: &Value) -> bool;
    /// `getCatalogPricing(provider, model)` (catalogOverride.js): `None` is `null`.
    fn catalog_pricing(&self, provider: &Value, model: &Value) -> Option<Value>;
    /// `calculateCostFromTokens(tokens, pricing)`
    fn calculate_cost_from_tokens(&self, tokens: &Value, pricing: &Value) -> f64;
}

/// `process.env[name]`: `None` when unset (an empty value is `Some("")`).
pub trait EnvSource: Send + Sync {
    fn var(&self, name: &str) -> Option<String>;
}

pub struct ProcessEnv;

impl EnvSource for ProcessEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
    }
}

/// The injected services, bundled so a function takes one `&Deps`.
pub struct Deps {
    pub uuid: Box<dyn UuidGen>,
    pub api_key: Box<dyn ApiKeyGen>,
    pub pricing: Box<dyn PricingSource>,
    pub env: Box<dyn EnvSource>,
}

/// `x || fallback` on an environment value read through [`EnvSource::var`]: unset and "" fall back.
pub fn env_or(env: &dyn EnvSource, name: &str, fallback: &str) -> String {
    match env.var(name) {
        Some(v) if !v.is_empty() => v,
        _ => fallback.to_string(),
    }
}
