//! Connection-driven per-provider path of `buildModelsList` (route.js 368-701), static-resolvable
//! subset only.
//!
//! Inputs are the ORIGINAL repo shapes — the `Value`s the original repos return (`getProviderConnections`
//! priority-sorted rows, `getCombos`, `getCustomModels`, `getModelAliases`, `getDisabledModels`) —
//! passed in by the caller; this module does no I/O and reads no clock (`now`-free, like the route).
//! Byte-exact rules ported here:
//! - `activeConnectionByProvider` (route.js 410-426): first `isActive !== false` connection per
//!   provider, plus the `{id:"noauth"}` pseudo-connection for `category === "free"` providers with
//!   `noAuth` and no connection (route.js used `FREE_PROVIDERS` = registry category "free").
//! - `staticAlias` = registry primary alias (`PROVIDER_ID_TO_ALIAS[id] || id`), `outputAlias` =
//!   `(conn.providerSpecificData.prefix || getProviderAlias(id) || staticAlias).trim()` with
//!   `getProviderAlias` = uiProviders alias, and `catalogProvider = providerId` for non-compatible
//!   providers.
//! - Merges: explicit `enabledModels` (blank/non-string filtered, Set-dedup in order), custom
//!   models whose `providerAlias` equals staticAlias/outputAlias/providerId, and model aliases
//!   prefixed with outputAlias/, staticAlias/ or providerId/ (prefix stripped), all unioned in
//!   order through a Set.
//! - Per id: kind = custom kind || static kind || `inferKindFromUnknownModelId`; kind/disabled
//!   filters; model object `{id, object, owned_by}` + `capabilities` when truthy + the
//!   `context_length` / `max_completion_tokens` / `thinking_levels` block for chat kinds.
//! - Final dedup by id keeping the first occurrence (route.js 693-699).
//!
//! [`Unsupported`] is the typed boundary for everything else — the function then returns a reason,
//! never a partial list: compatible providers, azure pooling, live resolvers without explicit
//! `enabledModels`, and combos. Model ids whose capabilities need the pattern resolver ARE
//! resolved now: `capabilities.rs` ports `getCapabilitiesForModel` over the artifact's
//! `capabilities` section, so unknown LLM ids take the pattern/floor path like route.js 641.

use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::LazyLock;

use crate::{Catalog, CatalogError, model_kind};

/// The voices of `PROVIDER_MODELS` that open-sse/config/ttsModels.js adds to the registry, by
/// provider. Written by `rust/tools/generate-model-info.mjs`.
static VOICES: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    // A broken artifact is a build mistake: `the_voices_parse` catches it.
    serde_json::from_str(include_str!("../data/tts-voices.json")).unwrap_or_default()
});

fn voices_of(provider_id: &str) -> impl Iterator<Item = &'static str> {
    let voices = VOICES.get(provider_id).and_then(Value::as_array);
    voices.into_iter().flatten().filter_map(Value::as_str)
}

/// `LLM_KIND` (route.js 219).
pub const LLM_KIND: &str = "llm";

/// `LIVE_MODEL_RESOLVERS` keys (route.js 72-207): a connection for one of these providers without
/// explicit `enabledModels` fetches a live catalog, which is outside the artifact-resolvable subset.
pub const LIVE_MODEL_RESOLVER_PROVIDERS: [&str; 13] = [
    "minimax",
    "opencode",
    "kiro",
    "qoder",
    "qoder-cn",
    "kimchi",
    "github",
    "clinepass",
    "cline",
    "grok-cli",
    "cursor",
    "zed",
    "commandcode",
];

/// Typed out-of-scope boundary: the original would need the network, azure pooling, live
/// resolvers or combo aggregation, so no byte-exact list exists. Pattern-resolvable capability
/// ids stopped being a boundary when capabilities.rs ported the static resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported(pub String);

impl Unsupported {
    /// The machine-comparable reason string (`{"unsupported": "<reason>"}` in the probe).
    pub fn reason(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unsupported: {}", self.0)
    }
}

/// What happens when a provider in `LIVE_MODEL_RESOLVERS` (route.js 72-207) has a connection
/// without explicit `enabledModels`, so route.js 540-560 would call its resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveResolverPolicy {
    /// Every resolver is treated as failed, which is exactly what happens offline: the
    /// `catch` at route.js 557-560 logs and keeps the pre-resolver `rawModelIds`, so the
    /// provider still emits its static models with static capabilities. Byte-exact against
    /// the original with `globalThis.fetch` overridden to reject (the differential harness).
    OfflineFallback,
    /// Refuse the whole call with an [`Unsupported`] naming the provider: a live catalog
    /// would be needed, which is outside the artifact-resolvable subset.
    Unsupported,
}

/// The DB-derived inputs exactly as the original repositories return them (route.js 373-407).
/// `connections` must already be the `getProviderConnections()` output (priority-sorted rows);
/// this module applies the `isActive !== false` filter itself, like route.js 376.
pub struct ModelInputs<'a> {
    pub connections: &'a [Value],
    pub combos: &'a [Value],
    pub custom_models: &'a [Value],
    pub model_aliases: &'a Map<String, Value>,
    pub disabled: &'a Map<String, Value>,
    /// Behaviour for `LIVE_MODEL_RESOLVERS` providers without explicit `enabledModels`.
    pub live_resolvers: LiveResolverPolicy,
}

/// The catalogs the caller fetched, by provider id: `{"models": [{"id", "capabilities"?}]}`, or
/// `null` when the fetch failed. A provider that is absent was not asked.
pub type LiveCatalogs = Map<String, Value>;

/// `buildModelsList(kindFilter)` (route.js 368-701) without any fetched catalog.
pub fn build_models_list(
    catalog: &Catalog,
    inputs: &ModelInputs<'_>,
    kind_filter: &[&str],
) -> Result<Vec<Value>, Unsupported> {
    build_models_list_with_live(catalog, inputs, &LiveCatalogs::new(), kind_filter)
}

/// `buildModelsList(kindFilter)`: combos first (route.js 436-458), then the zero-connection static
/// fallback or the connection-driven per-provider path.
pub fn build_models_list_with_live(
    catalog: &Catalog,
    inputs: &ModelInputs<'_>,
    live: &LiveCatalogs,
    kind_filter: &[&str],
) -> Result<Vec<Value>, Unsupported> {
    let mut models = combo_models(catalog, inputs.combos, kind_filter);
    models.extend(provider_models_list(catalog, inputs, live, kind_filter)?);
    Ok(dedup_by_id(models))
}

/// route.js 429-458.
fn combo_models(catalog: &Catalog, combos: &[Value], kind_filter: &[&str]) -> Vec<Value> {
    let by_name: HashMap<&str, &Value> = combos
        .iter()
        .filter_map(|combo| Some((js_str(combo, "name")?, combo)))
        .collect();
    let lookup: Map<String, Value> = combos
        .iter()
        .filter_map(|combo| Some((js_str(combo, "name")?.to_owned(), combo["models"].clone())))
        .collect();
    let resolve = |seat: &str| combo_seat_capabilities(catalog, seat);
    let mut entries = Vec::new();
    for combo in combos {
        let kind = js_prop_truthy(combo, "kind").unwrap_or(LLM_KIND);
        if !kind_filter.contains(&kind) {
            continue;
        }
        let mut entry = Map::new();
        entry.insert("id".into(), combo["name"].clone());
        entry.insert("object".into(), Value::String("model".into()));
        entry.insert("owned_by".into(), Value::String("combo".into()));
        if ["webSearch", "webFetch"].contains(&kind) {
            entry.insert("kind".into(), Value::String(kind.to_owned()));
        } else {
            let seats: Vec<String> = combo_seats(combo).map(str::to_owned).collect();
            if let Some(caps) =
                catalog.aggregate_combo_capabilities(&seats, Some(&lookup), Some(&resolve), 0)
            {
                entry.insert("capabilities".into(), Value::Object(caps));
            }
            let limits = combo_seat_limits(catalog, combo, &by_name, &mut Vec::new());
            for (key, limit) in ["context_length", "max_completion_tokens"]
                .into_iter()
                .zip(limits)
            {
                if let Some(limit) = limit {
                    entry.insert(key.into(), limit);
                }
            }
        }
        entries.push(Value::Object(entry));
    }
    entries
}

fn combo_seats(combo: &Value) -> impl Iterator<Item = &str> {
    let seats = combo["models"].as_array();
    seats.into_iter().flatten().filter_map(Value::as_str)
}

/// `comboSeatLimits` (route.js 317-363): the smallest `[contextWindow, maxOutput]` of all seats,
/// nested combos included. `visiting` holds the names on the current path.
fn combo_seat_limits<'a>(
    catalog: &Catalog,
    combo: &'a Value,
    by_name: &HashMap<&str, &'a Value>,
    visiting: &mut Vec<&'a str>,
) -> [Option<Value>; 2] {
    let name = js_str(combo, "name");
    if let Some(name) = name {
        if visiting.contains(&name) {
            return [None, None];
        }
        visiting.push(name);
    }
    let mut limits = [None, None];
    for seat in combo_seats(combo) {
        let plain = seat.find('/').is_none_or(|slash| slash == 0);
        let found = match by_name.get(seat).filter(|_| plain) {
            Some(nested) => combo_seat_limits(catalog, nested, by_name, visiting),
            None => {
                let caps = combo_seat_capabilities(catalog, seat)
                    .unwrap_or_else(|| catalog.get_capabilities_for_model(None, Some(seat), None));
                ["contextWindow", "maxOutput"].map(|key| finite_number(caps.get(key)))
            }
        };
        for (limit, value) in limits.iter_mut().zip(found) {
            let Some(value) = value else { continue };
            let smaller = limit
                .as_ref()
                .is_none_or(|limit: &Value| value.as_f64() < limit.as_f64());
            if smaller {
                *limit = Some(value);
            }
        }
    }
    if name.is_some() {
        visiting.pop();
    }
    limits
}

/// `comboSeatCapabilities` (route.js 59-68).
fn combo_seat_capabilities(catalog: &Catalog, seat: &str) -> Option<Map<String, Value>> {
    let (alias, model) = seat
        .split_once('/')
        .filter(|(alias, _)| !alias.is_empty())?;
    let model = without_thinking_level(model).trim();
    // `ALIAS_TO_PROVIDER_ID`: the UI aliases overwrite the registry's, the last entry wins.
    let ui = catalog.ui_providers().iter().rev();
    let registry = catalog.providers().iter().rev();
    let provider = ui
        .filter(|ui| ui.alias.as_deref() == Some(alias))
        .map(|ui| ui.id.as_str())
        .chain(
            registry
                .filter(|provider| provider.primary_alias() == alias)
                .map(|provider| provider.id.as_str()),
        )
        .next()
        .unwrap_or(alias);
    Some(catalog.get_capabilities_for_model(Some(provider), Some(model), Some(provider)))
}

/// `.replace(/\([^()]+\)\s*$/, "")`.
fn without_thinking_level(model: &str) -> &str {
    model
        .trim_end()
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
        .filter(|(_, level)| !level.is_empty() && !level.contains(')'))
        .map_or(model, |(base, _)| base)
}

fn provider_models_list(
    catalog: &Catalog,
    inputs: &ModelInputs<'_>,
    live: &LiveCatalogs,
    kind_filter: &[&str],
) -> Result<Vec<Value>, Unsupported> {
    let has_active_connection = inputs
        .connections
        .iter()
        .any(|conn| !matches!(js_prop(conn, "isActive"), Some(Value::Bool(false))));
    if !has_active_connection {
        // route.js 460-492: zero active connections -> the static fallback (custom models
        // included, no alias merge), byte-proven by d1-static-models.mjs.
        static_fallback(catalog, inputs, kind_filter)
    } else {
        connection_models(catalog, inputs, live, kind_filter)
    }
}

/// `buildModelsList` serialized as the canonical GET response body
/// (`{"object":"list","data":[...]}`, route.js 729).
pub fn models_list_response(models: &[Value]) -> Result<String, CatalogError> {
    let mut response = Map::new();
    response.insert("object".into(), Value::String("list".into()));
    response.insert("data".into(), Value::Array(models.to_vec()));
    serde_json::to_string(&Value::Object(response))
        .map_err(|error| CatalogError::Serialize(error.to_string()))
}

/// `capabilitiesFromServiceKind` (capabilities.js:74-83): typed model kinds map to input/output
/// capability deltas; every other kind is `null`. Returned verbatim, never merged over defaults.
pub fn capabilities_from_service_kind(kind: &str) -> Option<Value> {
    match kind {
        "imageToText" => Some(json!({ "vision": true })),
        "image" => Some(json!({ "imageOutput": true })),
        "stt" => Some(json!({ "audioInput": true })),
        "tts" => Some(json!({ "audioOutput": true })),
        "embedding" => Some(json!({ "tools": false })),
        _ => None,
    }
}

/// `inferKindFromUnknownModelId` (route.js 241-247): substring probes on the lowercased id,
/// first match wins.
pub fn infer_kind_from_unknown_model_id(model_id: &str) -> &'static str {
    let lower = model_id.to_lowercase();
    if lower.contains("embed") {
        return "embedding";
    }
    const TTS_MARKERS: [&str; 4] = ["tts", "speech", "audio", "voice"];
    if TTS_MARKERS.iter().any(|marker| lower.contains(marker)) {
        return "tts";
    }
    const IMAGE_MARKERS: [&str; 8] = [
        "image",
        "imagen",
        "dalle",
        "dall-e",
        "flux",
        "sdxl",
        "sd-",
        "stable-diffusion",
    ];
    if IMAGE_MARKERS.iter().any(|marker| lower.contains(marker)) {
        return "image";
    }
    LLM_KIND
}

/// route.js 460-492: the static fallback, plus the custom-model tail (477-492).
fn static_fallback(
    catalog: &Catalog,
    inputs: &ModelInputs<'_>,
    kind_filter: &[&str],
) -> Result<Vec<Value>, Unsupported> {
    let mut models = Vec::new();
    for provider in catalog.providers() {
        if !catalog.provider_matches_kinds_ui(&provider.id, kind_filter) {
            continue;
        }
        let alias = provider.primary_alias();
        for model in &provider.models {
            if !kind_filter.contains(&model_kind(model)) {
                continue;
            }
            // route.js 467: disabled under the PROVIDER_MODELS key or the provider id.
            if is_disabled(inputs.disabled, alias, &model.id)
                || is_disabled(inputs.disabled, &provider.id, &model.id)
            {
                continue;
            }
            // route.js 472: `getCapabilitiesForModel(alias, model.id)` — the FULL computed
            // caps, which is exactly the artifact's per-model `capabilities` field (the same
            // source Catalog::openai_models_response uses; `capabilitiesById` is only the
            // connection path's delta overlay).
            let mut entry = Map::new();
            entry.insert("id".into(), Value::String(format!("{alias}/{}", model.id)));
            entry.insert("object".into(), Value::String("model".into()));
            entry.insert("owned_by".into(), Value::String(alias.to_owned()));
            if let Some(caps) = model.capabilities.clone().filter(|caps| !caps.is_empty()) {
                entry.insert("capabilities".into(), Value::Object(caps));
            }
            models.push(Value::Object(entry));
        }
    }
    // These lists come last in `PROVIDER_MODELS`; their key is the provider's id.
    for provider_id in VOICES.keys() {
        if !kind_filter.contains(&"tts")
            || !catalog.provider_matches_kinds_ui(provider_id, kind_filter)
        {
            continue;
        }
        for voice in voices_of(provider_id) {
            if is_disabled(inputs.disabled, provider_id, voice) {
                continue;
            }
            let caps = catalog.get_capabilities_for_model(Some(provider_id), Some(voice), None);
            models.push(json!({
                "id": format!("{provider_id}/{voice}"),
                "object": "model",
                "owned_by": provider_id,
                "capabilities": caps,
            }));
        }
    }
    // route.js 477-492: custom models without an active connection are LLM-only by schema and
    // carry no capabilities.
    if kind_filter.contains(&LLM_KIND) {
        for custom in inputs.custom_models {
            if !js_truthy(js_prop(custom, "id")) {
                continue;
            }
            let kind = js_prop_truthy(custom, "type");
            if kind.is_some_and(|value| value != "llm") {
                continue;
            }
            let Some(provider_alias) = js_str(custom, "providerAlias").filter(|a| !a.is_empty())
            else {
                continue;
            };
            let model_id = js_to_string(js_prop(custom, "id")).trim().to_owned();
            if model_id.is_empty() {
                continue;
            }
            models.push(json!({
                "id": format!("{provider_alias}/{model_id}"),
                "object": "model",
                "owned_by": provider_alias,
            }));
        }
    }
    Ok(dedup_by_id(models))
}

/// route.js 493-690: one loop over `activeConnectionByProvider` (real connections first, then the
/// FREE noAuth pseudo-connections).
fn connection_models(
    catalog: &Catalog,
    inputs: &ModelInputs<'_>,
    live: &LiveCatalogs,
    kind_filter: &[&str],
) -> Result<Vec<Value>, Unsupported> {
    // route.js 376: `connections.filter(c => c.isActive !== false)`.
    let active: Vec<&Value> = inputs
        .connections
        .iter()
        .filter(|conn| !matches!(js_prop(conn, "isActive"), Some(Value::Bool(false))))
        .collect();

    // route.js 410-415: the first connection per provider wins, in list order.
    let mut connected: Vec<(String, Value)> = Vec::new();
    for conn in active {
        let Some(provider) = js_str(conn, "provider") else {
            return Err(Unsupported(
                "connection provider is not a string".to_string(),
            ));
        };
        if !connected.iter().any(|(id, _)| id == provider) {
            connected.push((provider.to_string(), conn.clone()));
        }
    }
    // route.js 417-426: FREE_PROVIDERS entries with noAuth get `{id:"noauth"}` pseudo-connections.
    for provider in catalog.providers() {
        if provider.category != "free" || !provider.no_auth {
            continue;
        }
        if !connected.iter().any(|(id, _)| *id == provider.id) {
            connected.push((
                provider.id.clone(),
                json!({ "id": "noauth", "provider": provider.id, "isActive": true }),
            ));
        }
    }

    let mut models = Vec::new();
    for (provider_id, conn) in &connected {
        // route.js 495: `providerMatchesKinds(providerId, kindFilter)` over AI_PROVIDERS.
        if !catalog.provider_matches_kinds_ui(provider_id, kind_filter) {
            continue;
        }
        let provider = catalog.provider_by_id(provider_id);
        // route.js 497: `PROVIDER_ID_TO_ALIAS[providerId] || providerId`.
        let static_alias = provider.map_or(provider_id.as_str(), Provider::primary_alias);
        // route.js 498-502: `prefix || getProviderAlias(providerId) || staticAlias`, trimmed.
        // getProviderAlias is the uiProviders alias (providers.js r.uiAlias || r.alias).
        let ui_alias = catalog
            .ui_provider(provider_id)
            .and_then(|ui| ui.alias.as_deref())
            .filter(|alias| !alias.is_empty());
        let psd = conn.get("providerSpecificData");
        let chosen = match psd.and_then(|data| data.get("prefix")) {
            Some(Value::String(prefix)) if !prefix.is_empty() => prefix.clone(),
            Some(other) if js_truthy(Some(other)) => {
                // The original throws on `.trim()` here (route 500), never a list.
                return Err(Unsupported(format!(
                    "non-string prefix on connection for {provider_id}"
                )));
            }
            _ => ui_alias
                .map(str::to_owned)
                .unwrap_or_else(|| static_alias.to_owned()),
        };
        let output_alias = chosen.trim();
        // route.js 514-516: a custom gateway is looked up in the synced catalog by its prefix.
        let compatible = ["openai-compatible-", "anthropic-compatible-"];
        let compatible = compatible
            .iter()
            .any(|start| provider_id.starts_with(start));
        let catalog_provider = if compatible {
            output_alias
        } else {
            provider_id.as_str()
        };
        // route.js 505-509: azure pools deployment names across the provider's connections.
        if provider_id == "azure" {
            return Err(Unsupported(
                "azure pooling: provider azure has an active connection".to_string(),
            ));
        }
        let compatible = provider_id.starts_with("openai-compatible-")
            || provider_id.starts_with("anthropic-compatible-");
        let enabled = psd.and_then(|data| data.get("enabledModels"));
        let has_explicit = matches!(enabled, Some(Value::Array(items)) if !items.is_empty());
        let fetched = live.get(provider_id).filter(|_| !has_explicit);
        // route.js 536-538: without enabledModels the list comes from the provider itself.
        if compatible && !has_explicit && fetched.is_none() {
            return Err(Unsupported(format!("compatible provider: {provider_id}")));
        }
        let live_models: Vec<(&str, &Value)> = fetched
            .and_then(|catalog| catalog["models"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|model| Some((js_str(model, "id")?, &model["capabilities"])))
            .collect();
        // Only a live resolver (route.js 540-560) gives its models a kind and capabilities.
        let live_caps_by_id: HashMap<&str, &Value> = if compatible {
            HashMap::new()
        } else {
            live_models.iter().copied().collect()
        };

        let provider_models: &[crate::Model] =
            provider.map_or(&[], |provider| provider.models.as_slice());
        let static_kind_by_id: HashMap<&str, &str> = provider_models
            .iter()
            .map(|model| (model.id.as_str(), model_kind(model)))
            .chain(voices_of(provider_id).map(|voice| (voice, "tts")))
            .collect();

        // route.js 540-541: live catalogs only run without explicit enabledModels. Under the
        // strict policy the whole call is refused; under OfflineFallback the resolver throws
        // and route.js 557-560 keeps rawModelIds — the static id list built below.
        if LIVE_MODEL_RESOLVER_PROVIDERS.contains(&provider_id.as_str())
            && !has_explicit
            && fetched.is_none()
            && inputs.live_resolvers == LiveResolverPolicy::Unsupported
        {
            return Err(Unsupported(format!(
                "live model resolver without explicit enabledModels: {provider_id}"
            )));
        }

        // route.js 523-531: explicit enabledModels drop blank and non-string entries, then
        // Set-dedup in order; otherwise the provider's static model ids.
        let raw_model_ids: Vec<String> = if has_explicit {
            let Some(Value::Array(items)) = enabled else {
                unreachable!("has_explicit implies an array");
            };
            let mut seen = HashSet::new();
            let mut ids = Vec::new();
            for item in items {
                let Value::String(model_id) = item else {
                    continue;
                };
                if !model_id.trim().is_empty() && seen.insert(model_id.clone()) {
                    ids.push(model_id.clone());
                }
            }
            ids
        } else if !live_models.is_empty() {
            live_models.iter().map(|(id, _)| (*id).to_owned()).collect()
        } else {
            provider_models
                .iter()
                .map(|model| model.id.clone())
                .chain(voices_of(provider_id).map(str::to_owned))
                .collect()
        };

        // route.js 562-575: strip one outputAlias/, staticAlias/ or providerId/ prefix (first
        // match wins), then drop ids blank after trim (keeping the untrimmed value).
        let prefixes = [output_alias, static_alias, provider_id.as_str()];
        let mut model_ids = Vec::new();
        for raw in &raw_model_ids {
            let mut stripped = raw.as_str();
            for prefix in prefixes {
                let marked = format!("{prefix}/");
                if let Some(rest) = stripped.strip_prefix(&marked) {
                    stripped = rest;
                    break;
                }
            }
            if !stripped.trim().is_empty() {
                model_ids.push(stripped.to_owned());
            }
        }

        // route.js 577-593: custom models whose providerAlias matches this provider.
        let mut custom_kind_by_id: HashMap<String, String> = HashMap::new();
        let mut custom_model_ids = Vec::new();
        for custom in inputs.custom_models {
            if !js_truthy(js_prop(custom, "id")) {
                continue;
            }
            let kind =
                match js_prop_truthy(custom, "kind").or_else(|| js_prop_truthy(custom, "type")) {
                    // `getModelKind(m) || LLM_KIND`
                    None => LLM_KIND.to_string(),
                    Some(kind) => kind.to_string(),
                };
            // route.js 584: imageToText customs are vision chat models — keep them for llm lists.
            let matches_filter = kind_filter.contains(&kind.as_str())
                || (kind == "imageToText" && kind_filter.contains(&LLM_KIND));
            if !matches_filter {
                continue;
            }
            // route.js 585-586: strict equality against all three aliases.
            let alias = js_str(custom, "providerAlias");
            if alias != Some(static_alias)
                && alias != Some(output_alias)
                && alias != Some(provider_id.as_str())
            {
                continue;
            }
            let Some(id) = js_prop(custom, "id") else {
                unreachable!("id checked truthy above");
            };
            let model_id = js_to_string(Some(id)).trim().to_owned();
            if model_id.is_empty() {
                continue;
            }
            custom_kind_by_id.insert(model_id.clone(), kind);
            custom_model_ids.push(model_id);
        }

        // route.js 595-616: alias-map values under this provider's three prefixes; the prefix
        // gate is the filter — a non-matching value never reaches the strip.
        let mut alias_model_ids = Vec::new();
        for value in inputs.model_aliases.values() {
            let Some(full) = value.as_str() else {
                continue;
            };
            if !full.contains('/') {
                continue;
            }
            let mut stripped: Option<&str> = None;
            for prefix in prefixes {
                let marked = format!("{prefix}/");
                if let Some(rest) = full.strip_prefix(&marked) {
                    stripped = Some(rest);
                    break;
                }
            }
            let Some(stripped) = stripped else {
                continue;
            };
            if !stripped.trim().is_empty() {
                alias_model_ids.push(stripped.to_owned());
            }
        }

        // route.js 618: Set union in [modelIds, customModelIds, aliasModelIds] order.
        let mut merged: Vec<String> = Vec::new();
        let mut seen_merged = HashSet::new();
        for model_id in model_ids
            .into_iter()
            .chain(custom_model_ids)
            .chain(alias_model_ids)
        {
            if seen_merged.insert(model_id.clone()) {
                merged.push(model_id);
            }
        }

        for model_id in &merged {
            // route.js 621-624. The fetched catalogs carry no type, so their kind is always llm.
            let custom_kind = custom_kind_by_id.get(model_id);
            let live_caps = live_caps_by_id.get(model_id.as_str());
            let kind = custom_kind
                .map(String::as_str)
                .or_else(|| live_caps.map(|_| LLM_KIND))
                .or_else(|| static_kind_by_id.get(model_id.as_str()).copied())
                .unwrap_or_else(|| infer_kind_from_unknown_model_id(model_id));
            // route.js 626-627.
            let allow_as_llm = kind == "imageToText" && kind_filter.contains(&LLM_KIND);
            if !kind_filter.contains(&kind) && !allow_as_llm {
                continue;
            }
            // route.js 628 + 408.
            if is_disabled(inputs.disabled, output_alias, model_id)
                || is_disabled(inputs.disabled, static_alias, model_id)
                || is_disabled(inputs.disabled, provider_id, model_id)
            {
                continue;
            }
            // route.js 639-641: fetched capabilities, then service-kind caps, then the static
            // resolver getCapabilitiesForModel(providerId, modelId, catalogProvider).
            let service_caps = live_caps
                .filter(|caps| js_truthy(Some(caps)))
                .map(|caps| (*caps).clone())
                .or_else(|| custom_kind.and_then(|k| capabilities_from_service_kind(k)));
            let caps = match service_caps {
                Some(caps) => Some(caps),
                None if kind == LLM_KIND => {
                    Some(Value::Object(catalog.get_capabilities_for_model(
                        Some(provider_id),
                        Some(model_id),
                        Some(catalog_provider),
                    )))
                }
                None => None,
            };

            let mut entry = Map::new();
            entry.insert(
                "id".into(),
                Value::String(format!("{output_alias}/{model_id}")),
            );
            entry.insert("object".into(), Value::String("model".into()));
            entry.insert("owned_by".into(), Value::String(output_alias.to_owned()));
            if let Some(caps) = &caps {
                entry.insert("capabilities".into(), caps.clone());
            }
            // route.js 650-667: snake_case limits filled from the static table when the caps are
            // partial, plus the selectable reasoning levels.
            if kind == LLM_KIND || allow_as_llm {
                let mut context = caps
                    .as_ref()
                    .and_then(|caps| finite_number(caps.get("contextWindow")));
                let mut max_output = caps
                    .as_ref()
                    .and_then(|caps| finite_number(caps.get("maxOutput")));
                if context.is_none() || max_output.is_none() {
                    // route.js 656-660: fresh resolver call fills the gaps (service-kind caps
                    // are often partial). The resolver never fails, so no boundary here.
                    let fallback = catalog.get_capabilities_for_model(
                        Some(provider_id),
                        Some(model_id),
                        Some(catalog_provider),
                    );
                    if context.is_none() {
                        context = finite_number(fallback.get("contextWindow"));
                    }
                    if max_output.is_none() {
                        max_output = finite_number(fallback.get("maxOutput"));
                    }
                }
                if let Some(value) = context {
                    entry.insert("context_length".into(), value);
                }
                if let Some(value) = max_output {
                    entry.insert("max_completion_tokens".into(), value);
                }
                if let Some(levels) = catalog
                    .thinking_levels_for(Some(provider_id), Some(model_id))
                    .as_deref()
                    .filter(|l| !l.is_empty())
                {
                    entry.insert(
                        "thinking_levels".into(),
                        Value::Array(
                            levels
                                .iter()
                                .map(|level| Value::String(level.to_owned()))
                                .collect(),
                        ),
                    );
                }
            }
            models.push(Value::Object(entry));
        }

        // route.js 672-689: the provider itself as {alias}/search / {alias}/fetch. Unreachable
        // for the ["llm"] filter; kept for the general kindFilter.
        let info = catalog.ui_provider(provider_id);
        if kind_filter.contains(&"webSearch") && info.is_some_and(|ui| ui.has_search_config) {
            models.push(json!({
                "id": format!("{output_alias}/search"),
                "object": "model",
                "kind": "webSearch",
                "owned_by": output_alias,
            }));
        }
        if kind_filter.contains(&"webFetch") && info.is_some_and(|ui| ui.has_fetch_config) {
            models.push(json!({
                "id": format!("{output_alias}/fetch"),
                "object": "model",
                "kind": "webFetch",
                "owned_by": output_alias,
            }));
        }
    }
    Ok(dedup_by_id(models))
}

/// route.js 693-699: drop falsy ids and later duplicates, keeping the first occurrence.
fn dedup_by_id(models: Vec<Value>) -> Vec<Value> {
    let mut published = HashSet::new();
    let mut unique = Vec::new();
    for model in models {
        let id = model.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() || !published.insert(id.to_owned()) {
            continue;
        }
        unique.push(model);
    }
    unique
}

/// route.js 408: `Array.isArray(disabledByAlias[alias]) && disabledByAlias[alias].includes(id)`.
fn is_disabled(disabled: &Map<String, Value>, alias: &str, model_id: &str) -> bool {
    disabled
        .get(alias)
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(model_id)))
}

/// JS truthiness on a property value (`m?.id`, `provider?.noAuth`, ...).
fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number
            .as_f64()
            .is_some_and(|value| value.is_finite() && value != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `value[key]` when truthy, else None (`m.kind || m.type` consulting semantics).
fn js_prop_truthy<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match value.get(key) {
        Some(inner) if js_truthy(Some(inner)) => inner.as_str().filter(|text| !text.is_empty()),
        _ => None,
    }
}

/// String property read (`conn.provider`, `conn.providerSpecificData.prefix`).
fn js_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn js_prop<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

/// `String(value)` for the scalar shapes custom-model ids can take; compound shapes are rejected
/// as unsupported because the original would emit `[object Object]` style ids nobody seeds.
fn js_to_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => {
            if let Some(int) = number.as_i64() {
                int.to_string()
            } else if let Some(uint) = number.as_u64() {
                uint.to_string()
            } else {
                number
                    .as_f64()
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            }
        }
        _ => String::new(),
    }
}

/// `Number.isFinite(value)` on a JSON property, returning the original JSON number.
fn finite_number(value: Option<&Value>) -> Option<Value> {
    value
        .filter(|value| value.as_f64().is_some_and(f64::is_finite))
        .cloned()
}

use crate::Provider;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Full artifact-shaped provider fixture with one model per entry in `models`.
    fn fx_provider(
        id: &str,
        aliases: &[&str],
        category: &str,
        no_auth: bool,
        models: &[Value],
    ) -> Value {
        json!({
            "id": id,
            "aliases": aliases,
            "category": category,
            "serviceKinds": ["llm"],
            "noAuth": no_auth,
            "models": models,
        })
    }

    fn fx_model(id: &str, kind: &str, caps: Value) -> Value {
        json!({
            "id": id,
            "name": id,
            "kind": kind,
            "type": kind,
            "contextLength": 200000,
            "upstreamModelId": null,
            "supportedFormats": null,
            "targetFormat": null,
            "params": [],
            "strip": [],
            "capabilities": caps,
        })
    }

    fn fx_catalog(providers: Vec<Value>, ui: Vec<Value>, thinking: Value) -> Catalog {
        let models: usize = providers
            .iter()
            .map(|provider| provider["models"].as_array().map_or(0, Vec::len))
            .sum();
        // The resolver floor of the fixture is the per-model fixture caps, so the connection
        // path's `getCapabilitiesForModel` (route.js 641) returns the same limits the stored
        // per-model caps claim; unknown ids resolve to it instead of being refused.
        let artifact = json!({
            "schemaVersion": 1,
            "frozenCommit": crate::fixture_frozen_commit(),
            "counts": {"providers": providers.len(), "models": models, "aliases": 0},
            "aliases": {},
            "providers": providers,
            "uiProviders": ui,
            "thinkingLevels": thinking,
            "capabilities": {
                "default": caps_llm(),
                "models": {},
                "providers": {},
                "patterns": [],
                "modalityKeys": [],
                "commandcodeTextOnly": [],
            },
        });
        Catalog::from_test_json(&artifact.to_string()).expect("fixture catalog loads")
    }

    fn caps_llm() -> Value {
        json!({
            "vision": true, "pdf": false, "audioInput": false, "videoInput": false,
            "imageOutput": false, "audioOutput": false, "search": false, "tools": true,
            "reasoning": true, "thinkingFormat": "openai", "thinkingCanDisable": true,
            "thinkingRange": null, "thinkingEffortSupported": false,
            "contextWindow": 200000, "maxOutput": 64000
        })
    }

    fn conn(provider: &str, extra: Value) -> Value {
        let mut row = json!({
            "id": format!("conn-{provider}"),
            "provider": provider,
            "authType": "apikey",
            "name": "seed",
            "priority": 1,
            "isActive": true,
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        });
        if !extra.is_null() {
            row["providerSpecificData"] = extra;
        }
        row
    }

    fn empty_inputs<'a>(
        connections: &'a [Value],
        customs: &'a [Value],
        aliases: &'a Map<String, Value>,
        disabled: &'a Map<String, Value>,
    ) -> ModelInputs<'a> {
        ModelInputs {
            connections,
            combos: &[],
            custom_models: customs,
            model_aliases: aliases,
            disabled,
            live_resolvers: LiveResolverPolicy::OfflineFallback,
        }
    }

    fn ids(models: &[Value]) -> Vec<String> {
        models
            .iter()
            .map(|model| model["id"].as_str().expect("id").to_string())
            .collect()
    }

    #[test]
    fn the_voices_parse() {
        assert!(voices_of("google-tts").any(|voice| voice == "vi"));
    }

    #[test]
    fn zero_connections_take_the_static_fallback_with_customs() {
        let catalog = fx_catalog(
            vec![
                fx_provider(
                    "deep",
                    &["deep"],
                    "apikey",
                    false,
                    &[fx_model("m1", "llm", caps_llm())],
                ),
                fx_provider(
                    "tts",
                    &["tts"],
                    "apikey",
                    false,
                    &[fx_model("speak", "llm", caps_llm())],
                ),
            ],
            vec![
                json!({"id": "deep", "alias": null, "category": null, "serviceKinds": null,
                       "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
                json!({"id": "tts", "alias": null, "category": null,
                       "serviceKinds": ["tts"], "noAuth": false,
                       "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let aliases = Map::new();
        let disabled = Map::new();
        let custom =
            json!({"providerAlias": "deep", "id": "  custom-x  ", "type": "llm", "name": "x"});
        let vision =
            json!({"providerAlias": "deep", "id": "vision-x", "type": "imageToText", "name": "v"});
        let aliasless = json!({"id": "nope", "type": "llm"});
        let customs = [custom, vision, aliasless];
        let inputs = empty_inputs(&[], &customs, &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        // tts provider is skipped by serviceKinds; imageToText customs are connection-only.
        assert_eq!(ids(&models), vec!["deep/m1", "deep/custom-x"]);
        let custom_entry = &models[1];
        assert_eq!(custom_entry["owned_by"], "deep");
        assert!(custom_entry.get("capabilities").is_none());
    }

    #[test]
    fn static_fallback_respects_disabled_models() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[
                    fx_model("m1", "llm", caps_llm()),
                    fx_model("m2", "llm", caps_llm()),
                ],
            )],
            vec![
                json!({"id": "deep", "alias": null, "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let aliases = Map::new();
        let mut disabled = Map::new();
        disabled.insert("deep".to_string(), json!(["m1"]));
        let inputs = empty_inputs(&[], &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert_eq!(ids(&models), vec!["deep/m2"]);
    }

    #[test]
    fn noauth_free_provider_gets_a_pseudo_connection_with_ui_alias_output() {
        let catalog = fx_catalog(
            vec![
                fx_provider(
                    "freellm",
                    &["free-alias"],
                    "free",
                    true,
                    &[fx_model("fa", "llm", caps_llm())],
                ),
                fx_provider(
                    "paid",
                    &["paid"],
                    "apikey",
                    false,
                    &[fx_model("pa", "llm", caps_llm())],
                ),
                fx_provider(
                    "tierfree",
                    &["tf"],
                    "freeTier",
                    true,
                    &[fx_model("tfa", "llm", caps_llm())],
                ),
            ],
            vec![
                json!({"id": "freellm", "alias": "ff", "category": null, "serviceKinds": null,
                       "noAuth": true, "hasSearchConfig": false, "hasFetchConfig": false}),
                json!({"id": "paid", "alias": null, "category": null, "serviceKinds": null,
                       "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
                json!({"id": "tierfree", "alias": null, "category": null, "serviceKinds": null,
                       "noAuth": true, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({"freellm": {"fa": ["none", "high"]}}),
        );
        let connections = vec![conn("paid", Value::Null)];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        // tierfree is freeTier, not FREE_PROVIDERS: no pseudo-connection. freellm is emitted via
        // the noauth pseudo-connection with the ui alias and the full connection block.
        assert_eq!(ids(&models), vec!["paid/pa", "ff/fa"]);
        let free_entry = &models[1];
        assert_eq!(free_entry["context_length"], 200000);
        assert_eq!(free_entry["max_completion_tokens"], 64000);
        assert_eq!(free_entry["thinking_levels"], json!(["none", "high"]));
        assert_eq!(free_entry["capabilities"]["reasoning"], true);
    }

    #[test]
    fn inactive_connections_fall_back_to_static() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[fx_model("m1", "llm", caps_llm())],
            )],
            vec![
                json!({"id": "deep", "alias": null, "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let mut row = conn("deep", json!({"prefix": "ghost"}));
        row["isActive"] = json!(false);
        let connections = vec![row];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert_eq!(ids(&models), vec!["deep/m1"]);
        assert!(models[0].get("context_length").is_none());
    }

    #[test]
    fn first_active_connection_per_provider_wins() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[fx_model("m1", "llm", caps_llm())],
            )],
            vec![
                json!({"id": "deep", "alias": null, "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let mut winner = conn("deep", Value::Null);
        winner["priority"] = json!(1);
        let mut loser = conn("deep", json!({"prefix": "second"}));
        loser["priority"] = json!(2);
        let connections = vec![winner, loser];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert_eq!(ids(&models), vec!["deep/m1"]);
    }

    #[test]
    fn prefix_override_trims_and_enabled_models_filter_dedup_and_strip() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[
                    fx_model("m1", "llm", caps_llm()),
                    fx_model("m2", "llm", caps_llm()),
                    fx_model("m3", "llm", caps_llm()),
                ],
            )],
            vec![
                json!({"id": "deep", "alias": "ui", "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let connections = vec![conn(
            "deep",
            json!({"prefix": "  pfx  ", "enabledModels": [
                "deep/m1", "pfx/m2", "  ", 42, null, "m3", "m1"
            ]}),
        )];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        // providerId/, outputAlias (prefix)/ prefixes stripped; blank and non-string dropped;
        // duplicates removed; the untrimmed static id survives.
        assert_eq!(ids(&models), vec!["pfx/m1", "pfx/m2", "pfx/m3"]);
    }

    #[test]
    fn custom_models_match_three_aliases_and_image_to_text_keeps_llm_slot() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[
                    fx_model("m1", "llm", caps_llm()),
                    fx_model("m2", "llm", caps_llm()),
                ],
            )],
            vec![
                json!({"id": "deep", "alias": "ui", "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({"deep": {"m2": ["high"]}}),
        );
        let connections = vec![conn("deep", json!({"enabledModels": ["m1"]}))];
        let customs = vec![
            // static id with imageToText kind: vision caps, limits + thinking from the table.
            json!({"providerAlias": "deep", "id": "m2", "type": "imageToText", "name": "v"}),
            // non-matching providerAlias is ignored for this provider.
            json!({"providerAlias": "other", "id": "zz", "type": "llm"}),
            // image kind drops out of the llm list entirely.
            json!({"providerAlias": "deep", "id": "img", "type": "image"}),
        ];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &customs, &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert_eq!(ids(&models), vec!["ui/m1", "ui/m2"]);
        let vision = &models[1];
        assert_eq!(vision["capabilities"], json!({"vision": true}));
        assert_eq!(vision["context_length"], 200000);
        assert_eq!(vision["max_completion_tokens"], 64000);
        assert_eq!(vision["thinking_levels"], json!(["high"]));
    }

    #[test]
    fn model_aliases_strip_prefixed_static_ids() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[
                    fx_model("m1", "llm", caps_llm()),
                    fx_model("m2", "llm", caps_llm()),
                ],
            )],
            vec![
                json!({"id": "deep", "alias": "ui", "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let connections = vec![conn("deep", json!({"enabledModels": ["m1"]}))];
        let mut aliases = Map::new();
        aliases.insert("a".to_string(), json!("deep/m2"));
        aliases.insert("b".to_string(), json!("ui/m1"));
        aliases.insert("c".to_string(), json!("other/zz"));
        aliases.insert("d".to_string(), json!(42));
        aliases.insert("e".to_string(), json!("no-slash"));
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert_eq!(ids(&models), vec!["ui/m1", "ui/m2"]);
    }

    #[test]
    fn disabled_models_are_checked_under_all_three_aliases() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[fx_model("m1", "llm", caps_llm())],
            )],
            vec![
                json!({"id": "deep", "alias": "ui", "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let connections = vec![conn("deep", Value::Null)];
        let aliases = Map::new();
        for (alias, expected) in [("ui", true), ("deep", true), ("nonsense", false)] {
            let mut disabled = Map::new();
            disabled.insert(alias.to_string(), json!(["m1"]));
            let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
            let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
            assert_eq!(models.is_empty(), expected, "alias {alias}");
            // Non-array values are ignored by isDisabled.
            let mut disabled = Map::new();
            disabled.insert(alias.to_string(), json!({"m1": true}));
            let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
            let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
            assert!(!models.is_empty());
        }
    }

    #[test]
    fn unknown_ids_infer_kinds_and_resolve_static_capabilities() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "deep",
                &["deep"],
                "apikey",
                false,
                &[fx_model("m1", "llm", caps_llm())],
            )],
            vec![
                json!({"id": "deep", "alias": null, "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let connections = vec![conn(
            "deep",
            json!({"enabledModels": [
                "text-embed-x", "voice-bot", "my-image-gen", "flux-thing", "plain-x"
            ]}),
        )];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        // infer kinds route embed/voice/image ids out of the llm list; plain-x resolves through
        // the ported static resolver to the fixture floor (caps are included because the JS
        // object is truthy, limits included).
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert_eq!(ids(&models), vec!["deep/plain-x"]);
        assert_eq!(models[0]["capabilities"], caps_llm());
        assert_eq!(models[0]["context_length"], 200000);
        assert_eq!(models[0]["max_completion_tokens"], 64000);
        assert_eq!(infer_kind_from_unknown_model_id("Speech-Studio"), "tts");
        assert_eq!(infer_kind_from_unknown_model_id("sd-xl-turbo"), "image");
        // A disabled unknown id never reaches the capability lookup, and enabledModels replaces
        // the static ids entirely, so every seeded id is filtered out.
        let mut disabled = Map::new();
        disabled.insert("deep".to_string(), json!(["plain-x"]));
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("list");
        assert!(models.is_empty());
    }

    #[test]
    fn unsupported_boundaries_name_their_reason() {
        let catalog = fx_catalog(
            vec![
                fx_provider(
                    "deep",
                    &["deep"],
                    "apikey",
                    false,
                    &[fx_model("m1", "llm", caps_llm())],
                ),
                fx_provider(
                    "kiro",
                    &["kr"],
                    "free",
                    false,
                    &[fx_model("m1", "llm", caps_llm())],
                ),
            ],
            vec![
                json!({"id": "deep", "alias": null, "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
                json!({"id": "kiro", "alias": null, "category": null, "serviceKinds": null,
                        "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}),
            ],
            json!({}),
        );
        let aliases = Map::new();
        let disabled = Map::new();

        let combos = [json!({"id": "c", "name": "combo", "kind": null, "models": ["deep/m1"]})];
        let connections = vec![conn("deep", Value::Null)];
        let inputs = ModelInputs {
            connections: &connections,
            combos: &combos,
            custom_models: &[],
            model_aliases: &aliases,
            disabled: &disabled,
            live_resolvers: LiveResolverPolicy::Unsupported,
        };
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("combo list");
        assert_eq!(ids(&models), vec!["combo", "deep/m1"]);
        assert_eq!(models[0]["owned_by"], "combo");
        assert_eq!(models[0]["context_length"], 200000);

        // A fetched catalog replaces the static ids; a failed fetch keeps them.
        let kiro = vec![conn("kiro", Value::Null)];
        let inputs = ModelInputs {
            connections: &kiro,
            combos: &[],
            ..inputs
        };
        for (fetched, expected) in [
            (
                json!({"models": [{"id": "image-x", "capabilities": {"tools": true}}]}),
                "kr/image-x",
            ),
            (Value::Null, "kr/m1"),
        ] {
            let live = Map::from_iter([("kiro".to_owned(), fetched)]);
            let models = build_models_list_with_live(&catalog, &inputs, &live, &[LLM_KIND])
                .expect("live list");
            assert_eq!(ids(&models), vec![expected]);
            assert_eq!(models[0]["context_length"], 200000);
        }

        for provider in ["openai-compatible-demo", "anthropic-compatible-demo"] {
            let connections = vec![conn(provider, Value::Null)];
            let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
            assert_eq!(
                build_models_list(&catalog, &inputs, &[LLM_KIND])
                    .unwrap_err()
                    .reason(),
                format!("compatible provider: {provider}")
            );
        }

        let connections = vec![conn("azure", Value::Null)];
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        assert_eq!(
            build_models_list(&catalog, &inputs, &[LLM_KIND])
                .unwrap_err()
                .reason(),
            "azure pooling: provider azure has an active connection"
        );

        for provider in LIVE_MODEL_RESOLVER_PROVIDERS {
            let connections = vec![conn(provider, Value::Null)];
            let inputs = ModelInputs {
                connections: &connections,
                combos: &[],
                custom_models: &[],
                model_aliases: &aliases,
                disabled: &disabled,
                live_resolvers: LiveResolverPolicy::Unsupported,
            };
            assert_eq!(
                build_models_list(&catalog, &inputs, &[LLM_KIND])
                    .unwrap_err()
                    .reason(),
                format!("live model resolver without explicit enabledModels: {provider}")
            );
        }
        // The same live-resolver provider with explicit enabledModels is resolvable.
        let connections = vec![conn("kiro", json!({"enabledModels": ["m1"]}))];
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        assert!(build_models_list(&catalog, &inputs, &[LLM_KIND]).is_ok());
        // Under the offline policy a live-resolver provider without enabledModels falls back
        // to its static ids (route.js 557-560 catch), like the original with fetch rejected.
        let connections = vec![conn("kiro", Value::Null)];
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models = build_models_list(&catalog, &inputs, &[LLM_KIND]).expect("offline list");
        assert_eq!(ids(&models), vec!["kr/m1"]);
    }

    #[test]
    fn service_kind_capabilities_and_dedup_match_the_route() {
        assert_eq!(
            capabilities_from_service_kind("imageToText"),
            Some(json!({"vision": true}))
        );
        assert_eq!(
            capabilities_from_service_kind("embedding"),
            Some(json!({"tools": false}))
        );
        assert_eq!(capabilities_from_service_kind("llm"), None);
        // Final dedup keeps the first occurrence of a duplicate id.
        let catalog = fx_catalog(
            vec![fx_provider(
                "a",
                &["a"],
                "apikey",
                false,
                &[fx_model("m", "llm", caps_llm())],
            )],
            vec![],
            json!({}),
        );
        let _ = catalog;
        let models = vec![
            json!({"id": "x/m", "object": "model", "owned_by": "first"}),
            json!({"id": "x/m", "object": "model", "owned_by": "second"}),
        ];
        let response = models_list_response(&dedup_by_id(models)).expect("response");
        assert_eq!(
            response,
            r#"{"object":"list","data":[{"id":"x/m","object":"model","owned_by":"first"}]}"#
        );
    }

    #[test]
    fn web_search_and_fetch_kinds_expose_the_provider_itself() {
        let catalog = fx_catalog(
            vec![fx_provider(
                "searchy",
                &["searchy"],
                "apikey",
                false,
                &[fx_model("m", "llm", caps_llm())],
            )],
            vec![json!({"id": "searchy", "alias": null, "category": null,
                        "serviceKinds": ["llm", "webSearch"], "noAuth": false,
                        "hasSearchConfig": true, "hasFetchConfig": false})],
            json!({}),
        );
        let connections = vec![conn("searchy", Value::Null)];
        let aliases = Map::new();
        let disabled = Map::new();
        let inputs = empty_inputs(&connections, &[], &aliases, &disabled);
        let models =
            build_models_list(&catalog, &inputs, &["webSearch", "webFetch"]).expect("list");
        assert_eq!(ids(&models), vec!["searchy/search"]);
        assert_eq!(models[0]["kind"], "webSearch");
    }

    #[test]
    fn truthy_and_string_helpers_follow_js_semantics() {
        assert!(js_truthy(Some(&json!("x"))));
        assert!(!js_truthy(Some(&json!(""))));
        assert!(!js_truthy(Some(&json!(0))));
        assert!(js_truthy(Some(&json!([]))));
        assert_eq!(js_to_string(Some(&json!(12))), "12");
        assert_eq!(js_to_string(Some(&json!(true))), "true");
        assert_eq!(finite_number(Some(&json!(200000))), Some(json!(200000)));
        assert_eq!(finite_number(Some(&json!("200000"))), None);
    }
}
