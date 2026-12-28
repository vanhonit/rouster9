//! What is laid over the static capability tables at run time: the catalog file synced from
//! models.dev (open-sse/providers/catalogOverride.js) and the capabilities a user ticked for a
//! custom model (customCapsOverride.js). `apply` is the middle of `refine` (capabilities.js), used
//! by both ports of `getCapabilitiesForModel`.
//!
//! Nothing is installed by default: tests, probes and the front-door modes keep the static answer.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use serde_json::{Map, Value};

const MODALITIES: [&str; 4] = ["vision", "pdf", "audioInput", "videoInput"];

/// `normalizeCodeBuddyProvider` (codebuddyCatalog.js): the provider id of a CodeBuddy id or alias.
pub fn codebuddy_provider(provider: &str) -> Option<&'static str> {
    match provider {
        "codebuddy-cn" | "cbcn" => Some("codebuddy-cn"),
        "codebuddy-intl" | "cbai" => Some("codebuddy-intl"),
        _ => None,
    }
}

/// `"zai-org/GLM-4.6V:free"` is `"glm-4.6v"`.
pub fn base_id(model: &str) -> String {
    let name = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    name.split(':').next().unwrap_or_default().to_owned()
}

/// The synced file, parsed again only when its time changes.
pub struct CatalogFile {
    path: PathBuf,
    held: Mutex<(Option<SystemTime>, Arc<Value>)>,
}

impl CatalogFile {
    pub fn new(path: PathBuf) -> Self {
        let held = Mutex::new((None, Arc::new(Value::Null)));
        Self { path, held }
    }

    pub fn load(&self) -> Arc<Value> {
        let changed = std::fs::metadata(&self.path).and_then(|file| file.modified());
        let changed = changed.ok();
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.0 != changed {
            let text = changed.and_then(|_| std::fs::read_to_string(&self.path).ok());
            let parsed = text.and_then(|text| serde_json::from_str(&text).ok());
            *held = (changed, Arc::new(parsed.unwrap_or(Value::Null)));
        }
        Arc::clone(&held.1)
    }
}

/// Provider node id or prefix, then model id, then the names of the ticked capabilities.
#[derive(Default)]
pub struct Declared(HashMap<String, Arc<HashMap<String, Vec<String>>>>);

impl Declared {
    /// `getCustomModels()` and `getProviderNodes()`. Only an explicit `true` declares something.
    pub fn from_rows(custom_models: &Value, nodes: &Value) -> Self {
        let rows: Vec<&Value> = match custom_models {
            Value::Array(rows) => rows.iter().collect(),
            Value::Object(rows) => rows.values().collect(),
            _ => Vec::new(),
        };
        let mut providers: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
        for row in rows {
            let (Some(provider), Some(model)) = (row["providerAlias"].as_str(), row["id"].as_str())
            else {
                continue;
            };
            let caps = row["caps"].as_object().into_iter().flatten();
            let ticked = caps.filter(|(_, value)| **value == Value::Bool(true));
            let ticked: Vec<String> = ticked.map(|(name, _)| name.clone()).collect();
            if !ticked.is_empty() {
                // The picker saves CodeBuddy's short alias, lookups use the provider id.
                let id = codebuddy_provider(provider).filter(|id| *id != provider);
                for key in std::iter::once(provider).chain(id) {
                    let models = providers.entry(key.to_owned()).or_default();
                    models.insert(model.to_owned(), ticked.clone());
                }
            }
        }
        let mut all: HashMap<_, _> = providers
            .into_iter()
            .map(|(provider, models)| (provider, Arc::new(models)))
            .collect();
        let mut prefixes = HashMap::new();
        for node in nodes.as_array().into_iter().flatten() {
            let (Some(prefix), Some(id)) = (node["prefix"].as_str(), node["id"].as_str()) else {
                continue;
            };
            if let Some(models) = all.get(id) {
                prefixes.insert(prefix.to_owned(), Arc::clone(models));
            }
        }
        // A provider id wins over a prefix of the same name.
        for (prefix, models) in prefixes {
            all.entry(prefix).or_insert(models);
        }
        Self(all)
    }

    fn get(&self, provider: &str, model: &str) -> Option<&Vec<String>> {
        self.0.get(provider)?.get(model)
    }
}

/// The two sources of one running server.
pub struct Overlay {
    file: CatalogFile,
    declared: Read,
}

/// The declared capabilities as the server holds them now. Called on every lookup: never blocks.
type Read = Box<dyn Fn() -> Arc<Declared> + Send + Sync>;

impl Overlay {
    pub fn new(catalog_file: PathBuf, declared: Read) -> Self {
        let file = CatalogFile::new(catalog_file);
        Self { file, declared }
    }

    fn apply(
        &self,
        result: &mut Map<String, Value>,
        catalog_provider: Option<&str>,
        model: &str,
        provider: Option<&str>,
    ) {
        if let Some(id) = catalog_provider.filter(|id| !id.is_empty()) {
            let catalog = self.file.load();
            let base = base_id(model);
            let known = &catalog["models"][format!("{id}:{base}")];
            for name in MODALITIES {
                if known[name] == Value::Bool(true) {
                    result.insert(name.into(), Value::Bool(true));
                }
            }
            // Written by `sync::thinking` for models the tables do not list.
            let rule = &catalog["thinking"][format!("{id}:{base}")];
            if rule["levels"].is_array() && result.get("reasoning") == Some(&Value::Bool(true)) {
                result.insert("thinkingLevels".into(), rule["levels"].clone());
                result.insert("thinkingCanDisable".into(), rule["canDisable"].clone());
            }
            let limits = &catalog["providers"][id];
            let own = [&limits[model], &limits[base.as_str()]];
            if let Some(limits) = own.into_iter().find(|limits| limits.is_object()) {
                for name in ["contextWindow", "maxOutput"] {
                    if limits[name].as_f64().is_some_and(|limit| limit > 0.0) {
                        result.insert(name.into(), limits[name].clone());
                    }
                }
            }
        }
        self.apply_declared(result, model, provider);
    }

    fn apply_declared(&self, result: &mut Map<String, Value>, model: &str, provider: Option<&str>) {
        if let Some(id) = provider.filter(|id| !id.is_empty()) {
            for name in (self.declared)().get(id, model).into_iter().flatten() {
                if let Some(value) = result.get_mut(name).filter(|value| value.is_boolean()) {
                    *value = Value::Bool(true);
                }
            }
        }
    }
}

static INSTALLED: RwLock<Option<Arc<Overlay>>> = RwLock::new(None);

pub fn install(overlay: Option<Arc<Overlay>>) {
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = overlay;
}

/// `applyDeclaredCaps` (capabilities.js): what the user ticked wins over a provider's own row.
pub fn apply_declared(result: &mut Map<String, Value>, model: &str, provider: Option<&str>) {
    let installed = INSTALLED.read().unwrap_or_else(PoisonError::into_inner);
    let installed = installed.clone();
    if let Some(overlay) = installed {
        overlay.apply_declared(result, model, provider);
    }
}

/// Lays the installed sources over `result`; does nothing when none is installed.
pub fn apply(
    result: &mut Map<String, Value>,
    catalog_provider: Option<&str>,
    model: &str,
    provider: Option<&str>,
) {
    let installed = INSTALLED.read().unwrap_or_else(PoisonError::into_inner);
    let installed = installed.clone();
    if let Some(overlay) = installed {
        overlay.apply(result, catalog_provider, model, provider);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_synced_rule_decides_the_thinking_of_a_new_model() {
        let file = std::env::temp_dir().join(format!("thinking-{}.json", std::process::id()));
        let rule = json!({"levels": ["low", "high"], "canDisable": false});
        let text = json!({"thinking": {"claude:claude-opus-9-9": rule}}).to_string();
        std::fs::write(&file, text).unwrap();
        let tables = crate::Catalog::load().unwrap();
        let ask = || {
            let (provider, model) = (Some("claude"), Some("claude-opus-9-9"));
            let caps = tables.get_capabilities_for_model(provider, model, None);
            let levels = tables.thinking_levels_for(provider, model);
            (caps["thinkingCanDisable"].clone(), levels)
        };
        let before = ask();
        install(Some(Arc::new(Overlay::new(
            file.clone(),
            Box::new(Arc::default),
        ))));
        let after = ask();
        install(None);
        std::fs::remove_file(file).unwrap();
        assert_eq!(before.0, json!(true));
        assert_eq!(after.0, json!(false));
        assert_eq!(after.1, Some(vec!["low".to_owned(), "high".to_owned()]));
    }
}
