#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fmt;

const ARTIFACT: &str = include_str!("../data/provider_registry.normalized.json");

/// The upstream commit the artifact was generated from (`frozenCommit` in the artifact;
/// `FROZEN_COMMIT` in rust/tools/generate-provider-registry.mjs). The guard and every test
/// fixture read this one constant, so a regeneration updates exactly one place.
pub const FROZEN_COMMIT_PREFIX: &str = "a905fa0e";

/// A fake `frozenCommit` for test fixtures: the real prefix plus a non-hex tail, so a fixture
/// never masquerades as a real commit while still passing the prefix guard.
#[cfg(test)]
pub(crate) fn fixture_frozen_commit() -> String {
    format!("{FROZEN_COMMIT_PREFIX}x")
}

pub mod capabilities;
pub mod connection;
pub mod overlay;
pub mod sync;
pub mod thinking_levels;

#[derive(Debug)]
pub enum CatalogError {
    Parse(String),
    Invalid(String),
    Serialize(String),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "catalog parse error: {message}"),
            Self::Invalid(message) => write!(f, "invalid catalog: {message}"),
            Self::Serialize(message) => write!(f, "catalog serialization error: {message}"),
        }
    }
}

impl std::error::Error for CatalogError {}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Provider {
    pub id: String,
    pub aliases: Vec<String>,
    pub category: String,
    #[serde(rename = "serviceKinds")]
    pub service_kinds: Vec<String>,
    #[serde(rename = "noAuth")]
    pub no_auth: bool,
    pub models: Vec<Model>,
    #[serde(
        rename = "thinkingFormat",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub thinking_format: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<Transport>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Transport {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(rename = "thinkingFormat", default)]
    pub thinking_format: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(rename = "type")]
    pub model_type: String,
    #[serde(rename = "contextLength")]
    pub context_length: Option<u64>,
    #[serde(rename = "upstreamModelId")]
    pub upstream_model_id: Option<String>,
    #[serde(rename = "supportedFormats")]
    pub supported_formats: Option<Vec<String>>,
    #[serde(rename = "targetFormat")]
    pub target_format: Option<String>,
    pub params: Vec<String>,
    pub strip: Vec<String>,
    pub capabilities: Option<Map<String, Value>>,
    /// Stored only when the by-id capability view differs; absence means identical to `capabilities`.
    #[serde(rename = "capabilitiesById")]
    pub capabilities_by_id: Option<Map<String, Value>>,
}

/// AI_PROVIDERS projection (providers.js buildProviderEntry) for one provider, safe fields only.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct UiProvider {
    pub id: String,
    pub alias: Option<String>,
    pub category: Option<String>,
    /// Registry array when non-empty; null encodes absent or empty (both mean ["llm"]).
    #[serde(rename = "serviceKinds")]
    pub service_kinds: Option<Vec<String>>,
    #[serde(rename = "noAuth")]
    pub no_auth: bool,
    #[serde(rename = "hasSearchConfig")]
    pub has_search_config: bool,
    #[serde(rename = "hasFetchConfig")]
    pub has_fetch_config: bool,
}

/// getThinkingLevels table: provider id -> model id -> selectable levels.
type ThinkingLevels = BTreeMap<String, BTreeMap<String, Vec<String>>>;

#[derive(Debug, Deserialize)]
struct Artifact {
    #[serde(rename = "schemaVersion")]
    schema_version: u64,
    #[serde(rename = "frozenCommit")]
    frozen_commit: String,
    counts: Counts,
    aliases: Map<String, Value>,
    providers: Vec<Provider>,
    #[serde(default, rename = "uiProviders")]
    ui_providers: Vec<UiProvider>,
    #[serde(default, rename = "thinkingLevels")]
    thinking_levels: ThinkingLevels,
    #[serde(default, rename = "thinkingLevelsResolver")]
    thinking_levels_resolver: Option<crate::thinking_levels::ThinkingResolver>,
    /// Static capability tables (generate-provider-registry.mjs v3). Optional so hand-built
    /// fixtures keep loading; the committed artifact always carries the section.
    #[serde(default, rename = "capabilities")]
    capabilities: Option<capabilities::CapsSection>,
}

#[derive(Debug, Deserialize)]
struct Counts {
    providers: usize,
    models: usize,
    aliases: usize,
}

pub struct Catalog {
    providers: Vec<Provider>,
    aliases: Map<String, Value>,
    ui_providers: Vec<UiProvider>,
    thinking_levels: ThinkingLevels,
    thinking_levels_resolver: Option<thinking_levels::ThinkingResolver>,
    capabilities: capabilities::CapsSection,
}

impl Catalog {
    pub fn load() -> Result<Self, CatalogError> {
        Self::from_json(ARTIFACT)
    }

    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }

    pub fn provider_by_id_or_alias(&self, value: &str) -> Option<&Provider> {
        self.providers
            .iter()
            .find(|provider| provider.id == value)
            .or_else(|| {
                self.aliases
                    .get(value)
                    .and_then(Value::as_str)
                    .and_then(|id| self.providers.iter().find(|provider| provider.id == id))
            })
    }

    pub fn provider_thinking_format(&self, provider: &str) -> Option<&str> {
        self.provider_by_id_or_alias(provider)
            .and_then(|entry| entry.thinking_format.as_deref())
    }

    pub fn transport_thinking_format(&self, provider: &str, target_format: &str) -> Option<&str> {
        self.provider_by_id_or_alias(provider)?
            .transports
            .iter()
            .find(|transport| transport.format.as_deref() == Some(target_format))
            .and_then(|transport| transport.thinking_format.as_deref())
    }

    /// Registry entry by exact provider id (`PROVIDER_MODELS[staticAlias]` resolves to the
    /// same entry: the artifact folds each registry alias's models into its provider).
    pub fn provider_by_id(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|provider| provider.id == id)
    }

    /// AI_PROVIDERS projection in `Object.entries(AI_PROVIDERS)` merge order (providers.js:104);
    /// empty when the artifact predates the section.
    pub fn ui_providers(&self) -> &[UiProvider] {
        &self.ui_providers
    }

    pub fn ui_provider(&self, id: &str) -> Option<&UiProvider> {
        self.ui_providers.iter().find(|ui| ui.id == id)
    }

    /// `getThinkingLevels(providerId, modelId)` (route.js 666-667); None when absent or no reasoning.
    pub fn thinking_levels(&self, provider_id: &str, model_id: &str) -> Option<&[String]> {
        self.thinking_levels
            .get(provider_id)?
            .get(model_id)
            .map(Vec::as_slice)
    }

    pub fn thinking_levels_for(
        &self,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Option<Vec<String>> {
        match self.thinking_levels_resolver.as_ref() {
            Some(resolver) => resolver.resolve(self, provider, model),
            None => model.and_then(|model| {
                self.thinking_levels(provider.unwrap_or(""), model)
                    .map(<[String]>::to_vec)
            }),
        }
    }

    /// Capabilities under the connection path's provider-id lookup (route.js 641/657):
    /// `capabilitiesById` when stored, else the identical `capabilities` field.
    pub fn capabilities_by_id(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Option<&Map<String, Value>> {
        let model = self
            .providers
            .iter()
            .find(|provider| provider.id == provider_id)?
            .models
            .iter()
            .find(|model| model.id == model_id)?;
        model
            .capabilities_by_id
            .as_ref()
            .or(model.capabilities.as_ref())
    }

    /// `providerMatchesKinds` over uiProviders (route.js 308-314): absent/empty serviceKinds
    /// mean ["llm"], and so does an id missing from uiProviders (no AI_PROVIDERS entry).
    pub fn provider_matches_kinds_ui(&self, id: &str, kind_filter: &[&str]) -> bool {
        let kinds = self
            .ui_provider(id)
            .and_then(|ui| ui.service_kinds.as_ref())
            .filter(|kinds| !kinds.is_empty());
        match kinds {
            Some(kinds) => kind_filter.iter().any(|k| kinds.iter().any(|s| s == k)),
            None => kind_filter.contains(&"llm"),
        }
    }

    /// Static fallback of `buildModelsList(['llm'])` with zero connections (route.js 460-475, 693-699).
    pub fn static_llm_models(&self) -> Vec<StaticModel<'_>> {
        let kind_filter = ["llm"];
        let mut seen = HashSet::new();
        let mut models = Vec::new();
        for provider in &self.providers {
            if !provider_matches_kinds(provider, &kind_filter) {
                continue;
            }
            let alias = provider.primary_alias();
            for model in &provider.models {
                if !kind_filter.contains(&model_kind(model)) {
                    continue;
                }
                let id = format!("{alias}/{}", model.id);
                if seen.insert(id.clone()) {
                    models.push(StaticModel { id, alias, model });
                }
            }
        }
        models
    }

    pub fn openai_models_response(&self) -> Result<String, CatalogError> {
        let data = self
            .static_llm_models()
            .into_iter()
            .map(|model| {
                let mut object = Map::new();
                object.insert("id".into(), Value::String(model.id));
                object.insert("object".into(), Value::String("model".into()));
                object.insert("owned_by".into(), Value::String(model.alias.to_owned()));
                if let Some(caps) = model.model.capabilities.as_ref().filter(|c| !c.is_empty()) {
                    object.insert("capabilities".into(), Value::Object(caps.clone()));
                }
                Value::Object(object)
            })
            .collect::<Vec<_>>();
        let mut response = Map::new();
        response.insert("object".into(), Value::String("list".into()));
        response.insert("data".into(), Value::Array(data));
        serde_json::to_string(&Value::Object(response))
            .map_err(|error| CatalogError::Serialize(error.to_string()))
    }

    fn from_json(json: &str) -> Result<Self, CatalogError> {
        let artifact: Artifact =
            serde_json::from_str(json).map_err(|error| CatalogError::Parse(error.to_string()))?;
        if artifact.schema_version != 1 {
            return Err(CatalogError::Invalid(format!(
                "schemaVersion must be 1, got {}",
                artifact.schema_version
            )));
        }
        if !artifact.frozen_commit.starts_with(FROZEN_COMMIT_PREFIX) {
            return Err(CatalogError::Invalid(format!(
                "frozenCommit does not begin with {FROZEN_COMMIT_PREFIX}"
            )));
        }
        for provider in &artifact.providers {
            if provider.id.is_empty() {
                return Err(CatalogError::Invalid("provider id is empty".into()));
            }
            for model in &provider.models {
                if model.id.is_empty() {
                    return Err(CatalogError::Invalid(format!(
                        "model id is empty in provider {}",
                        provider.id
                    )));
                }
            }
        }
        let provider_ids: HashSet<&str> =
            artifact.providers.iter().map(|p| p.id.as_str()).collect();
        for (alias, target) in &artifact.aliases {
            let target = target.as_str().ok_or_else(|| {
                CatalogError::Invalid(format!("alias {alias} target is not a string"))
            })?;
            if !provider_ids.contains(target) {
                return Err(CatalogError::Invalid(format!(
                    "alias {alias} targets missing provider {target}"
                )));
            }
        }
        let mut ui_ids = HashSet::new();
        for ui in &artifact.ui_providers {
            if ui.id.is_empty() {
                return Err(CatalogError::Invalid("ui provider id is empty".into()));
            }
            if !ui_ids.insert(ui.id.as_str()) {
                return Err(CatalogError::Invalid(format!(
                    "duplicate ui provider id: {}",
                    ui.id
                )));
            }
            if !provider_ids.contains(ui.id.as_str()) {
                return Err(CatalogError::Invalid(format!(
                    "ui provider {} is not a registry provider",
                    ui.id
                )));
            }
        }
        for provider_id in artifact.thinking_levels.keys() {
            if !provider_ids.contains(provider_id.as_str()) {
                return Err(CatalogError::Invalid(format!(
                    "thinkingLevels provider {provider_id} is not a registry provider"
                )));
            }
        }
        let model_count: usize = artifact.providers.iter().map(|p| p.models.len()).sum();
        if artifact.counts.providers != artifact.providers.len()
            || artifact.counts.models != model_count
            || artifact.counts.aliases != artifact.aliases.len()
        {
            return Err(CatalogError::Invalid(
                "artifact counts do not match data".into(),
            ));
        }
        // PROVIDER_CAPABILITIES keys are the runtime provider argument and may reference
        // hidden providers that are absent from the registry (devin-cli), so no membership
        // check is possible here — only shape and known-key checks (in CapsSection::validate).
        if let Some(caps) = &artifact.capabilities {
            caps.validate()?;
        }
        Ok(Self {
            providers: artifact.providers,
            aliases: artifact.aliases,
            ui_providers: artifact.ui_providers,
            thinking_levels: artifact.thinking_levels,
            thinking_levels_resolver: artifact.thinking_levels_resolver,
            capabilities: artifact.capabilities.unwrap_or_default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn from_test_json(json: &str) -> Result<Self, CatalogError> {
        Self::from_json(json)
    }
}

impl Provider {
    /// Registry alias (`entry.alias || entry.id`) that keys PROVIDER_MODELS.
    pub fn primary_alias(&self) -> &str {
        self.aliases
            .first()
            .map_or(self.id.as_str(), String::as_str)
    }
}

/// `providerMatchesKinds`: empty `serviceKinds` means `["llm"]`.
fn provider_matches_kinds(provider: &Provider, kind_filter: &[&str]) -> bool {
    if provider.service_kinds.is_empty() {
        return kind_filter.contains(&"llm");
    }
    kind_filter
        .iter()
        .any(|k| provider.service_kinds.iter().any(|s| s == k))
}

/// `modelKind`: `kind || type`, mapped through MODEL_TYPE_TO_KIND, default `llm`.
pub(crate) fn model_kind(model: &Model) -> &'static str {
    let raw = if !model.kind.is_empty() {
        model.kind.as_str()
    } else {
        model.model_type.as_str()
    };
    match raw {
        "image" => "image",
        "tts" => "tts",
        "embedding" => "embedding",
        "stt" => "stt",
        "imageToText" => "imageToText",
        "video" => "video",
        "systemone" => "systemone",
        _ => "llm",
    }
}

pub struct StaticModel<'a> {
    pub id: String,
    pub alias: &'a str,
    pub model: &'a Model,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact_value() -> Value {
        serde_json::from_str(ARTIFACT).expect("embedded artifact is valid")
    }

    #[test]
    fn embedded_counts_and_alias_lookup_are_valid() {
        let catalog = Catalog::load().expect("catalog loads");
        let artifact = artifact_value();
        let counts = artifact.get("counts").expect("counts");
        assert_eq!(catalog.providers().len(), counts["providers"]);
        assert_eq!(
            catalog
                .providers()
                .iter()
                .map(|p| p.models.len())
                .sum::<usize>(),
            counts["models"]
        );
        assert_eq!(catalog.aliases.len(), counts["aliases"]);
        assert_eq!(
            catalog
                .provider_by_id_or_alias("alicode-intl")
                .expect("provider")
                .id,
            "alicode-intl"
        );
        let alias = artifact["providers"][0]["aliases"][0]
            .as_str()
            .expect("alias");
        assert_eq!(
            catalog
                .provider_by_id_or_alias(alias)
                .expect("alias provider")
                .id,
            "alicode-intl"
        );
    }

    fn fixture(providers: Value) -> Catalog {
        let json = serde_json::json!({
            "schemaVersion": 1,
            "frozenCommit": crate::fixture_frozen_commit(),
            "counts": {"providers": 2, "models": 2, "aliases": 0},
            "aliases": {},
            "providers": providers
        })
        .to_string();
        Catalog::from_test_json(&json).expect("fixture loads")
    }

    fn fx_provider(id: &str, alias: &str, kinds: &[&str], caps: Value) -> Value {
        serde_json::json!({
            "id": id, "aliases": [alias], "category": "x",
            "serviceKinds": kinds, "noAuth": false,
            "models": [{
                "id": "m", "name": "x", "kind": "llm", "type": "llm",
                "contextLength": null, "upstreamModelId": null,
                "supportedFormats": null, "targetFormat": null,
                "params": [], "strip": [], "capabilities": caps
            }]
        })
    }

    #[test]
    fn llm_filter_alias_and_first_output() {
        let catalog = Catalog::load().expect("catalog loads");
        let models = catalog.static_llm_models();
        assert!(models.iter().all(|m| m.model.kind == "llm"));
        let first = &catalog.providers()[0];
        assert_eq!(
            models[0].id,
            format!("{}/{}", first.primary_alias(), first.models[0].id)
        );
        assert_eq!(models[0].alias, first.primary_alias());
    }

    #[test]
    fn response_has_exact_key_order() {
        let catalog = Catalog::load().expect("catalog loads");
        let value: Value =
            serde_json::from_str(&catalog.openai_models_response().expect("response"))
                .expect("JSON");
        let first = value["data"][0].as_object().expect("model");
        assert_eq!(
            first.keys().collect::<Vec<_>>(),
            vec!["id", "object", "owned_by", "capabilities"]
        );
    }

    #[test]
    fn null_capabilities_are_omitted() {
        let catalog = fixture(serde_json::json!([
            fx_provider("a", "al", &["llm"], Value::Null),
            fx_provider("b", "bl", &[], serde_json::json!({"k": 1}))
        ]));
        let value: Value =
            serde_json::from_str(&catalog.openai_models_response().expect("response"))
                .expect("JSON");
        let data = value["data"].as_array().expect("data");
        assert_eq!(
            data[0].as_object().expect("o").keys().collect::<Vec<_>>(),
            ["id", "object", "owned_by"]
        );
        assert_eq!(data[0]["owned_by"], "al");
        assert_eq!(data[1]["id"], "bl/m");
        assert_eq!(data[1]["capabilities"]["k"], 1);
    }

    #[test]
    fn non_llm_provider_is_excluded_by_service_kinds() {
        let catalog = fixture(serde_json::json!([
            fx_provider("a", "al", &["tts"], Value::Null),
            fx_provider("b", "bl", &["image", "llm"], Value::Null)
        ]));
        let models = catalog.static_llm_models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "bl/m");
    }

    #[test]
    fn duplicate_ids_keep_first() {
        let catalog = fixture(serde_json::json!([
            fx_provider("a", "same", &[], Value::Null),
            fx_provider("b", "same", &[], Value::Null)
        ]));
        let models = catalog.static_llm_models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model.name, "x");
        assert_eq!(models[0].id, "same/m");
    }

    #[test]
    fn corrupt_and_missing_metadata_are_errors() {
        assert!(matches!(
            Catalog::from_test_json("{}"),
            Err(CatalogError::Parse(_))
        ));
        let mut value = artifact_value();
        value["schemaVersion"] = Value::from(2);
        assert!(matches!(
            Catalog::from_test_json(&value.to_string()),
            Err(CatalogError::Invalid(_))
        ));
        let mut value = artifact_value();
        value["frozenCommit"] = Value::from("other");
        assert!(matches!(
            Catalog::from_test_json(&value.to_string()),
            Err(CatalogError::Invalid(_))
        ));
    }

    #[test]
    fn ui_providers_load_in_merge_order() {
        let catalog = Catalog::load().expect("catalog loads");
        let artifact = artifact_value();
        let ui_json = artifact["uiProviders"].as_array().expect("uiProviders");
        assert_eq!(catalog.ui_providers().len(), ui_json.len());
        assert_eq!(
            catalog.ui_providers().len(),
            artifact["counts"]["uiProviders"].as_u64().expect("count") as usize
        );
        for (ui, json) in catalog.ui_providers().iter().zip(ui_json.iter()) {
            assert_eq!(ui.id, json["id"].as_str().expect("id"));
            assert_eq!(ui.alias.as_deref(), json["alias"].as_str());
            assert_eq!(ui.category.as_deref(), json["category"].as_str());
            assert_eq!(ui.no_auth, json["noAuth"] == Value::Bool(true));
            assert_eq!(
                ui.has_search_config,
                json["hasSearchConfig"] == Value::Bool(true)
            );
            assert_eq!(
                ui.has_fetch_config,
                json["hasFetchConfig"] == Value::Bool(true)
            );
            match ui.service_kinds.as_deref() {
                None => assert!(json["serviceKinds"].is_null()),
                Some(kinds) => {
                    let json_kinds: Vec<&str> = json["serviceKinds"]
                        .as_array()
                        .expect("kinds")
                        .iter()
                        .map(|k| k.as_str().expect("kind"))
                        .collect();
                    assert!(!json_kinds.is_empty());
                    assert_eq!(kinds, json_kinds);
                }
            }
        }
        assert_eq!(
            catalog.ui_providers()[0].id,
            ui_json[0]["id"].as_str().expect("first id")
        );
        // uiAlias wins over the registry alias (providers.js buildProviderEntry).
        assert_eq!(
            catalog
                .ui_provider("deepseek")
                .expect("deepseek")
                .alias
                .as_deref(),
            Some("ds")
        );
        assert_eq!(catalog.ui_provider("gitlab").expect("gitlab").alias, None);
        assert!(
            catalog
                .ui_provider("tavily")
                .expect("tavily")
                .has_search_config
        );
        assert!(
            catalog
                .ui_provider("ollama")
                .expect("ollama")
                .has_fetch_config
        );
        assert!(catalog.ui_provider("no-such-provider").is_none());
    }

    #[test]
    fn thinking_levels_match_artifact_and_default_to_none() {
        let catalog = Catalog::load().expect("catalog loads");
        let artifact = artifact_value();
        let table = artifact["thinkingLevels"]
            .as_object()
            .expect("thinkingLevels");
        assert_eq!(
            table.len(),
            artifact["counts"]["thinkingLevels"]
                .as_u64()
                .expect("count") as usize
        );
        let mut checked = 0;
        for (provider_id, by_model) in table {
            for (model_id, levels) in by_model.as_object().expect("byModel") {
                let expected: Vec<String> = levels
                    .as_array()
                    .expect("levels")
                    .iter()
                    .map(|level| level.as_str().expect("string level").to_string())
                    .collect();
                assert!(!expected.is_empty());
                assert_eq!(
                    catalog.thinking_levels(provider_id, model_id),
                    Some(expected.as_slice())
                );
                checked += 1;
            }
        }
        assert_eq!(
            checked,
            artifact["counts"]["thinkingLevelModels"]
                .as_u64()
                .expect("count") as usize
        );
        assert_eq!(catalog.thinking_levels("no-such-provider", "m"), None);
    }

    #[test]
    fn capabilities_by_id_prefers_override_and_falls_back() {
        let catalog = Catalog::load().expect("catalog loads");
        let artifact = artifact_value();
        let expected_overrides = artifact["counts"]["capabilitiesById"]
            .as_u64()
            .expect("count");
        let mut overrides = 0;
        let mut fallbacks = 0;
        for provider in artifact["providers"].as_array().expect("providers") {
            let provider_id = provider["id"].as_str().expect("id");
            for model in provider["models"].as_array().expect("models") {
                let model_id = model["id"].as_str().expect("id");
                let actual = catalog.capabilities_by_id(provider_id, model_id);
                match model.get("capabilitiesById") {
                    Some(by_id) => {
                        assert_eq!(actual, Some(by_id.as_object().expect("object")));
                        assert_ne!(by_id, &model["capabilities"]);
                        overrides += 1;
                    }
                    None => {
                        assert_eq!(actual, model["capabilities"].as_object());
                        fallbacks += 1;
                    }
                }
            }
        }
        assert_eq!(overrides as u64, expected_overrides);
        assert!(fallbacks > 0);
        assert_eq!(catalog.capabilities_by_id("no-such-provider", "m"), None);
    }

    #[test]
    fn provider_matches_kinds_ui_follows_route_defaults() {
        let catalog = Catalog::load().expect("catalog loads");
        let artifact = artifact_value();
        let ui_json = artifact["uiProviders"].as_array().expect("uiProviders");
        let mut non_llm = 0;
        let mut llm_default = 0;
        for ui in ui_json {
            let id = ui["id"].as_str().expect("id");
            let matches_llm = catalog.provider_matches_kinds_ui(id, &["llm"]);
            let kinds = ui["serviceKinds"].as_array();
            match kinds {
                Some(kinds)
                    if !kinds.is_empty() && !kinds.iter().any(|k| k.as_str() == Some("llm")) =>
                {
                    assert!(!matches_llm);
                    let first = kinds[0].as_str().expect("kind");
                    assert!(catalog.provider_matches_kinds_ui(id, &[first]));
                    non_llm += 1;
                }
                _ => {
                    assert!(matches_llm);
                    llm_default += 1;
                }
            }
        }
        assert!(non_llm > 0);
        assert!(llm_default > 0);
        // route.js 308-314: an id with no AI_PROVIDERS entry still gets the ["llm"] default.
        assert!(catalog.provider_matches_kinds_ui("no-such-provider", &["llm"]));
        assert!(!catalog.provider_matches_kinds_ui("no-such-provider", &["webSearch"]));
    }

    #[test]
    fn fixture_without_new_sections_uses_defaults() {
        let catalog = fixture(serde_json::json!([
            fx_provider("a", "al", &["llm"], serde_json::json!({"k": 1})),
            fx_provider("b", "bl", &[], Value::Null)
        ]));
        assert!(catalog.ui_providers().is_empty());
        assert_eq!(catalog.ui_provider("a"), None);
        assert_eq!(catalog.thinking_levels("a", "m"), None);
        // absent capabilitiesById falls back to the identical `capabilities` field
        let caps = catalog.capabilities_by_id("a", "m").expect("fallback");
        assert_eq!(caps.get("k"), Some(&Value::from(1)));
        assert_eq!(
            caps,
            catalog.providers()[0].models[0]
                .capabilities
                .as_ref()
                .expect("caps")
        );
        assert!(catalog.provider_matches_kinds_ui("a", &["llm"]));
        assert!(!catalog.provider_matches_kinds_ui("a", &["webSearch"]));
        assert!(catalog.provider_matches_kinds_ui("zzz", &["llm"]));
        assert!(!catalog.provider_matches_kinds_ui("zzz", &["webSearch"]));
    }

    #[test]
    fn fixture_with_new_sections_loads_all_accessors() {
        let json = serde_json::json!({
            "schemaVersion": 1,
            "frozenCommit": crate::fixture_frozen_commit(),
            "counts": {"providers": 2, "models": 2, "aliases": 0},
            "aliases": {},
            "providers": [
                fx_provider("tokenrouter", "tr", &[], Value::Null),
                fx_provider("tavily", "tv", &["webSearch", "webFetch"], Value::Null)
            ],
            "uiProviders": [
                {
                    "id": "tokenrouter", "alias": null, "category": null,
                    "serviceKinds": null, "noAuth": true,
                    "hasSearchConfig": false, "hasFetchConfig": false
                },
                {
                    "id": "tavily", "alias": "tavily", "category": null,
                    "serviceKinds": ["webSearch", "webFetch"], "noAuth": false,
                    "hasSearchConfig": true, "hasFetchConfig": true
                }
            ],
            "thinkingLevels": {"tokenrouter": {"m": ["none", "high"]}}
        })
        .to_string();
        let catalog = Catalog::from_test_json(&json).expect("fixture loads");
        let tokenrouter = catalog.ui_provider("tokenrouter").expect("ui entry");
        assert_eq!(tokenrouter.alias, None);
        assert!(tokenrouter.no_auth);
        assert!(!tokenrouter.has_search_config);
        let tavily = catalog.ui_provider("tavily").expect("tv");
        assert_eq!(
            tavily.service_kinds.as_deref(),
            Some(["webSearch".to_string(), "webFetch".to_string()].as_slice())
        );
        assert_eq!(
            catalog.thinking_levels("tokenrouter", "m"),
            Some(["none".to_string(), "high".to_string()].as_slice())
        );
        assert_eq!(catalog.thinking_levels("tavily", "m"), None);
        assert!(!catalog.provider_matches_kinds_ui("tavily", &["llm"]));
        assert!(catalog.provider_matches_kinds_ui("tavily", &["webFetch"]));
        assert!(catalog.provider_matches_kinds_ui("tokenrouter", &["llm"]));
        // duplicate ui ids are rejected
        let mut bad = serde_json::json!({
            "schemaVersion": 1,
            "frozenCommit": crate::fixture_frozen_commit(),
            "counts": {"providers": 1, "models": 1, "aliases": 0},
            "aliases": {},
            "providers": [fx_provider("a", "al", &[], Value::Null)],
            "uiProviders": [
                {"id": "a", "alias": null, "category": null, "serviceKinds": null,
                 "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false},
                {"id": "a", "alias": null, "category": null, "serviceKinds": null,
                 "noAuth": false, "hasSearchConfig": false, "hasFetchConfig": false}
            ]
        })
        .to_string();
        assert!(matches!(
            Catalog::from_test_json(&bad),
            Err(CatalogError::Invalid(_))
        ));
        bad = serde_json::json!({
            "schemaVersion": 1,
            "frozenCommit": crate::fixture_frozen_commit(),
            "counts": {"providers": 1, "models": 1, "aliases": 0},
            "aliases": {},
            "providers": [fx_provider("a", "al", &[], Value::Null)],
            "thinkingLevels": {"not-a-provider": {"m": ["none"]}}
        })
        .to_string();
        assert!(matches!(
            Catalog::from_test_json(&bad),
            Err(CatalogError::Invalid(_))
        ));
    }
}
