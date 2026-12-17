//! `PROVIDERS` of `open-sse/providers/index.js`, verbatim (`data.rs`): the engine's provider
//! registry with the endpoints and the credentials layout that the normalized catalog artifact
//! leaves out on purpose. Read it through `providers()` / `provider(id)`; never hand-copy a value.

pub mod data;
mod oauth;

use serde_json::Value;
use std::sync::OnceLock;

/// The registry, parsed once. A malformed literal would fail every case that reads it, not one
/// input: the text is this crate's own, so the failure is left visible as an empty registry.
pub fn providers() -> &'static Value {
    static PROVIDERS: OnceLock<Value> = OnceLock::new();
    PROVIDERS.get_or_init(|| serde_json::from_str(data::PROVIDERS).unwrap_or(Value::Null))
}

/// `PROVIDERS[id]` with JS `PROVIDERS[id]?.y` semantics: an unknown id is `Value::Null`.
pub fn provider(id: &str) -> Value {
    providers().get(id).cloned().unwrap_or(Value::Null)
}

/// `PROVIDER_OAUTH` of the same module (`oauth.rs`): the OAuth client data of 26 providers, in the
/// original's key order. Built from the registry entries' `oauth` field, which `PROVIDERS` does not
/// carry (ADR-042: `services/oauthCredentialManager.js` reads `maxRefreshAgeMs`, `refreshLeadMs`).
pub fn provider_oauth() -> &'static Value {
    static OAUTH: OnceLock<Value> = OnceLock::new();
    OAUTH.get_or_init(|| serde_json::from_str(oauth::OAUTH).unwrap_or(Value::Null))
}

/// `PROVIDER_OAUTH[id]` with JS `PROVIDER_OAUTH[id]?.y` semantics: an unknown id is `Value::Null`.
pub fn provider_oauth_entry(id: &str) -> Value {
    provider_oauth().get(id).cloned().unwrap_or(Value::Null)
}
