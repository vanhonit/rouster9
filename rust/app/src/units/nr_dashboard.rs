//! What the dashboard pages read and change, besides keys, combos and provider keys (`nr_manage`):
//! settings, provider details, model aliases/custom/disabled lists, pricing, proxy pools and usage.
//! Standalone only, behind the dashboard login. Proof: rust/testkit/dashboard-diff.mjs.
//!
//! Stricter than the original: a setting this server does not act on is refused with 501 instead
//! of being stored, so the page never shows a switch that does nothing.
use std::collections::HashSet;

use axum::extract::{Query, Request};
use axum::http::Uri;
use axum::response::Response;
use nr_auth::dashboard_session::{hash_password, verify_password};
use nr_catalog::Catalog;
use nr_db::js;
use serde_json::{Map, Value, json};

use super::nr_manage::{
    Answer, Refusal, bad, call, finish, js_now, missing, object, public_connection, serve,
};
use crate::db::Database;

const MAX_PROMPT_CONFIG: usize = 1024 * 1024;
/// The settings the Rust server acts on, or that only the pages themselves read.
const SETTINGS: [&str; 31] = [
    "rtkEnabled",
    "headroomEnabled",
    "headroomUrl",
    "headroomCompressUserMessages",
    "headroomTimeoutMs",
    "headroomCodeAware",
    "headroomKompress",
    "cavemanEnabled",
    "cavemanLevel",
    "ponytailEnabled",
    "ponytailLevel",
    "customPromptEnabled",
    "customPrompt",
    "customPromptConfig",
    "pxpipeEnabled",
    "pxpipeAutoInstall",
    "pxpipeMinChars",
    "pxpipeTimeoutMs",
    "outboundProxyEnabled",
    "outboundProxyUrl",
    "outboundNoProxy",
    "comboStrategy",
    "comboStrategies",
    "comboStickyRoundRobinLimit",
    "fallbackStrategy",
    "stickyRoundRobinLimit",
    "providerStrategies",
    "requireApiKey",
    "requireLogin",
    "enableObservability",
    "quotaVisibility",
];
const PERIODS: [&str; 6] = ["today", "24h", "7d", "30d", "60d", "all"];
const PRICING_FIELDS: [&str; 5] = ["input", "output", "cached", "reasoning", "cache_creation"];
const LOCK: &str = "modelLock_";
const MAX_OVERRIDE_HEADERS: usize = 20;
const MAX_OVERRIDE_VALUE_UTF16: usize = 8192;
const BLOCKED_OVERRIDE_HEADERS: [&str; 17] = [
    "host",
    "content-length",
    "content-type",
    "connection",
    "transfer-encoding",
    "authorization",
    "cookie",
    "proxy-authorization",
    "www-authenticate",
    "proxy-authenticate",
    "x-api-key",
    "api-key",
    "x-auth-token",
    "x-access-token",
    "x-forwarded-for",
    "x-real-ip",
    "x-9r-peer-token",
];

fn sensitive_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "authorization",
        "token",
        "secret",
        "api-key",
        "apikey",
        "credential",
        "cookie",
    ]
    .iter()
    .any(|part| name.contains(part))
}

fn canonical_provider(id: &str) -> String {
    let key = id.to_ascii_lowercase();
    nr_xlate_shared::services_model::resolve_provider_alias(Value::String(key.clone()))
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or(key)
}

fn provider_overrides(database: &Database) -> Result<Value, Refusal> {
    Ok(call(database, "getSettings", &[])?["providerOverrides"].clone())
}

fn get_provider_overrides(database: &Database, id: &str) -> Result<Value, Refusal> {
    let canonical = canonical_provider(id);
    let saved = provider_overrides(database)?;
    let headers = saved[&canonical]["headers"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let headers: Map<String, Value> = headers
        .into_iter()
        .map(|(name, value)| {
            (
                name.clone(),
                if sensitive_header(&name) {
                    json!("[REDACTED]")
                } else {
                    value
                },
            )
        })
        .collect();
    let builtin = nr_xlate_shared::providers_registry::provider(&canonical)["headers"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let builtin: Map<String, Value> = builtin
        .into_iter()
        .map(|(name, value)| {
            (
                name.clone(),
                if sensitive_header(&name) {
                    json!("[REDACTED]")
                } else {
                    value
                },
            )
        })
        .collect();
    Ok(json!({"headers": headers, "builtinHeaders": builtin}))
}

fn put_provider_overrides(database: &Database, id: &str, body: &[u8]) -> Result<Value, Refusal> {
    let parsed: Value = serde_json::from_slice(body).map_err(|_| bad("Invalid JSON"))?;
    let canonical = canonical_provider(id);
    let settings = call(database, "getSettings", &[])?;
    let previous = settings["providerOverrides"][&canonical]["headers"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let headers = parsed.get("headers").filter(|value| !value.is_null());
    let mut clean = Map::new();
    if let Some(headers) = headers {
        let Some(headers) = headers.as_object() else {
            return Err(bad("headers must be an object"));
        };
        let entries: Vec<_> = headers
            .iter()
            .filter(|(_, value)| !value.is_null() && value.as_str() != Some(""))
            .collect();
        if entries.len() > MAX_OVERRIDE_HEADERS {
            return Err(bad("Too many headers (max 20)"));
        }
        for (name, value) in entries {
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err(bad(format!("Invalid header name: {name}")));
            }
            let Some(value) = value.as_str() else {
                return Err(bad(format!("Invalid value for header {name}")));
            };
            if value.contains('\r') || value.contains('\n') {
                return Err(bad(format!("Invalid value for header {name}")));
            }
            if value.encode_utf16().count() > MAX_OVERRIDE_VALUE_UTF16 {
                return Err(bad(format!("Header {name} value too long (max 8192)")));
            }
            if BLOCKED_OVERRIDE_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
                return Err(bad(format!("Header {name} cannot be overridden")));
            }
            if value == "[REDACTED]" {
                let Some(old) = previous.get(name).and_then(Value::as_str) else {
                    return Err(bad(format!(
                        "Cannot save redacted header {name} without an existing value"
                    )));
                };
                clean.insert(name.clone(), json!(old));
            } else {
                clean.insert(name.clone(), json!(value));
            }
        }
    }
    let mut all = settings["providerOverrides"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    // The answer shows what was saved, with the same redaction as GET.
    let shown = redacted(&clean);
    if clean.is_empty() {
        all.remove(&canonical);
    } else {
        all.insert(canonical, json!({"headers": clean}));
    }
    call(
        database,
        "updateSettings",
        &[json!({"providerOverrides": all})],
    )?;
    Ok(json!({"headers": shown}))
}

fn redacted(headers: &Map<String, Value>) -> Map<String, Value> {
    let shown = headers.iter().map(|(name, value)| {
        let value = if sensitive_header(name) {
            json!("[REDACTED]")
        } else {
            value.clone()
        };
        (name.clone(), value)
    });
    shown.collect()
}

fn unsupported(what: &str) -> Refusal {
    Refusal::Status(
        501,
        format!("{what} is not supported by the Rust server yet"),
    )
}

/// Name and quota support of a provider, by id or alias; null for a custom one. Written from the
/// original by rust/testkit/quota-cases.mjs.
pub(super) fn provider_ui(id: &str) -> &'static Value {
    static UI: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("provider_ui.json")).unwrap_or_default()
    });
    &UI[id]
}

/// `searchParams.get(name) || undefined`
struct Params(Vec<(String, String)>);

impl Params {
    fn get(&self, name: &str) -> Option<&str> {
        let found = self.0.iter().find(|(key, _)| key == name);
        found
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }
}

fn env_is_true(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| value == "true")
}

/// settings/route.js:19-23, without the sudo password the original also leaves in.
fn public_settings(mut settings: Value) -> Value {
    let set = |name: &str| js::truthy(js::get(&settings, name));
    let oidc = set("oidcIssuerUrl") && set("oidcClientId") && set("oidcClientSecret");
    for secret in ["password", "oidcClientSecret", "mitmSudoEncrypted"] {
        js::delete(&mut settings, secret);
    }
    js::set(&mut settings, "oidcConfigured", json!(oidc));
    settings
}

fn get_settings(database: &Database) -> Answer {
    let settings = call(database, "getSettings", &[])?;
    let has_password = js::truthy(js::get(&settings, "password"));
    let mut settings = public_settings(settings);
    for (name, value) in [
        ("enableRequestLogs", env_is_true("ENABLE_REQUEST_LOGS")),
        ("enableTranslator", env_is_true("ENABLE_TRANSLATOR")),
        ("hasPassword", has_password),
    ] {
        js::set(&mut settings, name, json!(value));
    }
    Ok((200, settings))
}

/// The hash of a new password, once the current one is proven. Without a saved password the login
/// takes `INITIAL_PASSWORD`, so that one is accepted too; the original knows only its default.
fn new_password(database: &Database, body: &Value) -> Result<Value, Refusal> {
    let password = body["newPassword"].as_str();
    let password = password.ok_or_else(|| bad("The new password must be text"))?;
    let current = body["currentPassword"].as_str().unwrap_or_default();
    let settings = call(database, "getSettings", &[])?;
    let hash = settings["password"]
        .as_str()
        .filter(|hash| !hash.is_empty());
    let first = hash.is_none() && ["", "123456"].contains(&current);
    if !first {
        if current.is_empty() {
            return Err(bad("Current password required"));
        }
        let initial = std::env::var("INITIAL_PASSWORD").ok();
        let proven = verify_password(Some(current), hash, initial.as_deref());
        if !proven.map_err(|_| Refusal::Failed)? {
            let message = "Invalid current password".to_owned();
            return Err(Refusal::Status(401, message));
        }
    }
    hash_password(password)
        .map(Value::String)
        .ok_or(Refusal::Failed)
}

/// `validatePromptConfig`, then the config without any other field.
fn prompt_config(config: &Value) -> Result<Value, Refusal> {
    let has_text = |value: &Value| {
        value
            .as_str()
            .is_some_and(|text| !js::trim(text).is_empty())
    };
    let (Some(presets), Some(active)) = (config["presets"].as_array(), config["active"].as_str())
    else {
        return Err(bad("Invalid prompt presets"));
    };
    if js::stringify(config).len() > MAX_PROMPT_CONFIG {
        return Err(bad("Prompt presets exceed 1 MB"));
    }
    let mut names = HashSet::new();
    let mut clean = Vec::new();
    for preset in presets {
        let name = preset["name"].as_str().unwrap_or_default();
        if name.is_empty() || name != js::trim(name) {
            return Err(bad("Enter a preset name"));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(bad("Preset names must be unique"));
        }
        let (Some(system), Some(pairs)) = (preset["system"].as_str(), preset["pairs"].as_array())
        else {
            return Err(bad("Invalid prompt preset"));
        };
        let whole = |pair: &Value| has_text(&pair["user"]) && has_text(&pair["assistant"]);
        if !pairs.iter().all(whole) {
            return Err(bad("Complete both messages in each pair"));
        }
        let pairs = pairs
            .iter()
            .map(|pair| json!({"user": pair["user"], "assistant": pair["assistant"]}));
        let pairs: Vec<_> = pairs.collect();
        clean.push(json!({"name": name, "system": system, "pairs": pairs}));
    }
    let is_there = clean.iter().any(|preset| preset["name"] == active);
    if is_there == clean.is_empty() || (clean.is_empty() && !active.is_empty()) {
        return Err(bad("Invalid active preset"));
    }
    Ok(json!({"active": active, "presets": clean}))
}

/// The checks of the token savers' settings.
fn check_savers(body: &mut Value) -> Result<(), Refusal> {
    if let Some(config) = body.get("customPromptConfig") {
        let config = prompt_config(config)?;
        js::set(body, "customPromptConfig", config);
    }
    let is = |name: &str, right: fn(&Value) -> bool| body.get(name).is_none_or(right);
    if !is("customPromptEnabled", Value::is_boolean) || !is("customPrompt", Value::is_string) {
        return Err(bad("Invalid custom prompt settings"));
    }
    let url = js::trim(body["headroomUrl"].as_str().unwrap_or_default());
    let parsed = reqwest::Url::parse(url).ok();
    if !url.is_empty() && !parsed.is_some_and(|url| ["http", "https"].contains(&url.scheme())) {
        return Err(bad("The Headroom URL must start with http:// or https://"));
    }
    Ok(())
}

fn patch_settings(database: &Database, body: &[u8]) -> Answer {
    let mut body = object(body)?;
    check_savers(&mut body)?;
    let mut hash = None;
    if js::truthy(&body["newPassword"]) {
        hash = Some(new_password(database, &body)?);
        js::delete(&mut body, "newPassword");
        js::delete(&mut body, "currentPassword");
    }
    let changes = body.as_object().ok_or_else(|| bad("Invalid settings"))?;
    // Switching off what this server does not do is fine: an imported backup may have it on.
    if let Some((name, _)) = changes
        .iter()
        .find(|(name, value)| !SETTINGS.contains(&name.as_str()) && **value != false)
    {
        return Err(unsupported(&format!("Setting {name}")));
    }
    let address = js::trim(body["outboundProxyUrl"].as_str().unwrap_or_default());
    if !address.is_empty() {
        crate::outbound::proxy_url(address).map_err(bad)?;
    }
    let combos = changes.keys().any(|name| name.starts_with("combo"));
    if let Some(hash) = hash {
        js::set(&mut body, "password", hash);
    }
    let settings = call(database, "updateSettings", &[body])?;
    crate::outbound::apply(&settings);
    if combos {
        nr_chat_handler::combo::reset_rotations();
    }
    Ok((200, public_settings(settings)))
}

fn connection(database: &Database, id: &str) -> Result<Value, Refusal> {
    let row = call(database, "getProviderConnectionById", &[json!(id)])?;
    if js::truthy(&row) {
        Ok(row)
    } else {
        Err(missing("Connection not found"))
    }
}

/// providers/[id]/route.js:103-165, without proxies and provider-specific fields.
fn put_provider(database: &Database, id: &str, body: &[u8]) -> Answer {
    let body = object(body)?;
    let existing = connection(database, id)?;
    let none = |value: &Value| !js::truthy(value) || value == "__none__";
    let specific = &body["providerSpecificData"];
    if body["connectionProxyEnabled"] == true || !none(&body["proxyPoolId"]) {
        return Err(unsupported("A connection proxy"));
    }
    if specific
        .as_object()
        .map_or(js::truthy(specific), |map| !map.is_empty())
    {
        return Err(unsupported("providerSpecificData"));
    }
    let mut update = Map::new();
    for name in [
        "name",
        "priority",
        "globalPriority",
        "defaultModel",
        "isActive",
        "testStatus",
        "lastError",
        "lastErrorAt",
    ] {
        if let Some(value) = body.get(name) {
            update.insert(name.to_owned(), value.clone());
        }
    }
    if js::truthy(&body["apiKey"]) && existing["authType"] == "apikey" {
        // Pasted keys end in a line break: `trim()`, as the original does (route.js:87).
        let key = body["apiKey"].as_str().unwrap_or_default().trim();
        if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(bad(
                "API Key has a space or a character that no key contains",
            ));
        }
        update.insert("apiKey".into(), json!(key));
    }
    let proxy = [
        "connectionProxyEnabled",
        "connectionProxyUrl",
        "connectionNoProxy",
    ];
    let has_proxy = proxy.iter().any(|name| body.get(name).is_some());
    let has_pool = body.get("proxyPoolId").is_some();
    let old = &existing["providerSpecificData"];
    if existing.get("providerSpecificData").is_some()
        || body.get("providerSpecificData").is_some()
        || has_proxy
        || has_pool
    {
        let mut merged = old.as_object().cloned().unwrap_or_default();
        if has_proxy {
            let text = |name: &str| json!(js::trim(body[name].as_str().unwrap_or_default()));
            merged.insert("connectionProxyEnabled".into(), json!(false));
            merged.insert("connectionProxyUrl".into(), text("connectionProxyUrl"));
            merged.insert("connectionNoProxy".into(), text("connectionNoProxy"));
        }
        if has_pool {
            merged.shift_remove("proxyPoolId");
        }
        update.insert("providerSpecificData".into(), Value::Object(merged));
    }
    let args = [json!(id), Value::Object(update)];
    let updated = call(database, "updateProviderConnection", &args)?;
    Ok((200, json!({"connection": public_connection(updated)})))
}

/// The five capabilities the pages show.
fn page_caps(catalog: &Catalog, provider: &str, model: &str) -> Map<String, Value> {
    let all = catalog.get_capabilities_for_model(Some(provider), Some(model), Some(provider));
    let shown = [
        "vision",
        "search",
        "reasoning",
        "contextWindow",
        "maxOutput",
    ];
    let shown = shown
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), all.get(name)?.clone())));
    shown.collect()
}

/// One row of `GET /api/models`; `id` is the provider the tables know, `caps` the saved overrides.
fn model_row(
    catalog: &Catalog,
    aliases: &Value,
    [provider, id, seat]: [&str; 3],
    [model, name]: [&str; 2],
    overrides: &Value,
) -> Value {
    let full = format!("{provider}/{model}");
    let alias = Some(js::get(aliases, &full)).filter(|alias| js::truthy(alias));
    let mut row = json!({
        "provider": provider, "model": model, "name": name, "fullModel": full,
        "routedModel": format!("{seat}/{model}"),
        "alias": alias.cloned().unwrap_or_else(|| json!(model)),
    });
    let levels = catalog.thinking_levels_for(Some(id), Some(model));
    if let Some(levels) = levels.filter(|levels| !levels.is_empty()) {
        js::set(&mut row, "thinking_levels", json!(levels));
    }
    let mut caps = page_caps(catalog, id, model);
    caps.extend(overrides.as_object().cloned().unwrap_or_default());
    js::set(&mut row, "caps", Value::Object(caps));
    row
}

/// models/route.js `GET`: every built-in model that is not switched off, then the user's own.
fn list_models(database: &Database) -> Answer {
    let aliases = call(database, "getModelAliases", &[])?;
    let disabled = call(database, "getDisabledModels", &[])?;
    let custom = call(database, "getCustomModels", &[])?;
    let catalog = Catalog::load().map_err(|error| {
        eprintln!("[API] model catalog: {error}");
        Refusal::Failed
    })?;
    // Written from the original by rust/testkit/quota-cases.mjs.
    let groups: Vec<Value> =
        serde_json::from_str(include_str!("ui_model_groups.json")).map_err(|_| Refusal::Failed)?;
    let mut rows = Vec::new();
    for group in &groups {
        let provider = group
            .as_str()
            .or_else(|| group["provider"].as_str())
            .unwrap_or_default();
        let ui = catalog.ui_provider(provider);
        let seat = ui.and_then(|ui| ui.alias.as_deref()).unwrap_or(provider);
        let off = [seat, provider].map(|name| js::get(&disabled, name));
        let off = off.into_iter().find_map(Value::as_array);
        let own = catalog
            .provider_by_id_or_alias(provider)
            .filter(|_| group.is_string());
        let own = own.into_iter().flat_map(|own| &own.models);
        let own = own.map(|model| [model.id.as_str(), model.name.as_str()]);
        let speech = group["models"].as_array().into_iter().flatten();
        let speech = speech.map(|pair| [0, 1].map(|at| pair[at].as_str().unwrap_or_default()));
        for [model, name] in own.chain(speech) {
            if off.is_none_or(|off| !off.iter().any(|id| id == model)) {
                let seats = [provider, provider, seat];
                rows.push(model_row(
                    &catalog,
                    &aliases,
                    seats,
                    [model, name],
                    &Value::Null,
                ));
            }
        }
    }
    // A row the built-in list already routes to would only hide the better one.
    let names = |row: &Value| [row["fullModel"].clone(), row["routedModel"].clone()];
    let known: HashSet<Value> = rows.iter().flat_map(names).collect();
    for own in custom.as_array().into_iter().flatten() {
        let kind = [&own["kind"], &own["type"]]
            .into_iter()
            .find(|kind| js::truthy(kind));
        let (Some(provider), Some(model)) = (own["providerAlias"].as_str(), own["id"].as_str())
        else {
            continue;
        };
        let full = json!(format!("{provider}/{model}"));
        if model.is_empty() || kind.is_some_and(|kind| kind != "llm") || known.contains(&full) {
            continue;
        }
        let mut ui = catalog.ui_providers().iter();
        let id = ui.rfind(|ui| ui.alias.as_deref() == Some(provider));
        let id = id.map_or(provider, |ui| ui.id.as_str());
        let name = own["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or(model);
        let seats = [provider, id, provider];
        rows.push(model_row(
            &catalog,
            &aliases,
            seats,
            [model, name],
            &own["caps"],
        ));
    }
    Ok((200, json!({"models": rows})))
}

/// models/route.js `PUT`
fn put_model_alias(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (model, alias) = (&body["model"], &body["alias"]);
    if !js::truthy(model) || !js::truthy(alias) {
        return Err(bad("Model and alias required"));
    }
    let saved = js::entries(&call(database, "getModelAliases", &[])?);
    if saved
        .iter()
        .any(|(key, value)| value == alias && model != key.as_str())
    {
        return Err(bad("Alias already in use"));
    }
    call(database, "setModelAlias", &[model.clone(), alias.clone()])?;
    Ok((
        200,
        json!({"success": true, "model": model, "alias": alias}),
    ))
}

fn put_alias(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (model, alias) = (&body["model"], &body["alias"]);
    if !js::truthy(model) || !js::truthy(alias) {
        return Err(bad("Model and alias required"));
    }
    call(database, "setModelAlias", &[alias.clone(), model.clone()])?;
    Ok((
        200,
        json!({"success": true, "model": model, "alias": alias}),
    ))
}

fn delete_alias(database: &Database, params: &Params) -> Answer {
    let alias = params.get("alias").ok_or_else(|| bad("Alias required"))?;
    call(database, "deleteModelAlias", &[json!(alias)])?;
    Ok((200, json!({"success": true})))
}

fn delete_custom(database: &Database, params: &Params) -> Answer {
    let (Some(alias), Some(id)) = (params.get("providerAlias"), params.get("id")) else {
        return Err(bad("providerAlias and id required"));
    };
    let kind = params.get("type").unwrap_or("llm");
    let row = json!({"providerAlias": alias, "id": id, "type": kind});
    call(database, "deleteCustomModel", &[row])?;
    Ok((200, json!({"success": true})))
}

fn get_disabled(database: &Database, params: &Params) -> Answer {
    let all = call(database, "getDisabledModels", &[])?;
    let Some(alias) = params.get("providerAlias") else {
        return Ok((200, json!({"disabled": all})));
    };
    let ids = Some(&all[alias]).filter(|ids| js::truthy(ids));
    Ok((200, json!({"ids": ids.cloned().unwrap_or(json!([]))})))
}

fn post_disabled(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (alias, ids) = (&body["providerAlias"], &body["ids"]);
    if !js::truthy(alias) || !ids.is_array() {
        return Err(bad("providerAlias and ids[] required"));
    }
    call(database, "disableModels", &[alias.clone(), ids.clone()])?;
    Ok((200, json!({"success": true})))
}

fn delete_disabled(database: &Database, params: &Params) -> Answer {
    let alias = params.get("providerAlias");
    let alias = alias.ok_or_else(|| bad("providerAlias required"))?;
    let ids: Vec<&str> = params.get("id").into_iter().collect();
    call(database, "enableModels", &[json!(alias), json!(ids)])?;
    Ok((200, json!({"success": true})))
}

/// The locks of `getActiveModelLocks` as (model, until).
fn active_locks(row: &Value, now: i64) -> Vec<(String, Value)> {
    let locks = js::entries(row).into_iter().filter_map(|(key, until)| {
        let model = key.strip_prefix(LOCK)?;
        let active = until.as_str().and_then(js::parse_iso_ms)? > now;
        let model = if model.is_empty() { "__all" } else { model };
        active.then(|| (model.to_owned(), until.clone()))
    });
    locks.collect()
}

fn availability(database: &Database) -> Answer {
    let rows = call(database, "getProviderConnections", &[])?;
    let now = js_now();
    let or = |values: [&Value; 3]| values.into_iter().find(|v| js::truthy(v)).cloned();
    let mut models = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let name = or([&row["name"], &row["email"], &row["id"]]).unwrap_or_default();
        let error = Some(&row["lastError"]).filter(|error| js::truthy(error));
        let entry = |model: &str, status: &str, until: Option<&Value>| {
            let mut entry = json!({"provider": row["provider"], "model": model, "status": status});
            if let Some(until) = until {
                js::set(&mut entry, "until", until.clone());
            }
            js::set(&mut entry, "connectionId", row["id"].clone());
            js::set(&mut entry, "connectionName", name.clone());
            js::set(&mut entry, "lastError", error.cloned().unwrap_or_default());
            entry
        };
        let locks = active_locks(row, now);
        if locks.is_empty() && row["testStatus"] == "unavailable" {
            models.push(entry("__all", "unavailable", None));
        }
        models.extend(
            locks
                .iter()
                .map(|(model, until)| entry(model, "cooldown", Some(until))),
        );
    }
    let count = models.len();
    Ok((200, json!({"models": models, "unavailableCount": count})))
}

fn clear_cooldown(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (Some(provider), Some(model)) = (body["provider"].as_str(), body["model"].as_str()) else {
        return Err(bad("Invalid request"));
    };
    if body["action"] != "clearCooldown" || provider.is_empty() || model.is_empty() {
        return Err(bad("Invalid request"));
    }
    let lock = format!("{LOCK}{model}");
    let rows = call(
        database,
        "getProviderConnections",
        &[json!({"provider": provider})],
    )?;
    for row in rows.as_array().into_iter().flatten() {
        if !js::truthy(js::get(row, &lock)) {
            continue;
        }
        let mut update = json!({});
        js::set(&mut update, &lock, Value::Null);
        if row["testStatus"] == "unavailable" {
            js::set(&mut update, "testStatus", json!("active"));
            js::set(&mut update, "lastError", Value::Null);
            js::set(&mut update, "lastErrorAt", Value::Null);
            js::set(&mut update, "backoffLevel", json!(0));
        }
        call(
            database,
            "updateProviderConnection",
            &[row["id"].clone(), update],
        )?;
    }
    Ok((200, json!({"ok": true})))
}

fn patch_pricing(database: &Database, body: &[u8]) -> Answer {
    let body: Value = serde_json::from_slice(body).map_err(|_| Refusal::Failed)?;
    if !js::is_object(&body) && !body.is_array() {
        return Err(bad("Invalid pricing data format"));
    }
    let nested = |value: &Value| value.is_object() || value.is_array();
    for (provider, models) in js::entries(&body) {
        if !nested(&models) {
            return Err(bad(format!("Invalid pricing for provider: {provider}")));
        }
        for (model, pricing) in js::entries(&models) {
            if !nested(&pricing) {
                return Err(bad(format!(
                    "Invalid pricing for model: {provider}/{model}"
                )));
            }
            for (key, value) in js::entries(&pricing) {
                if !PRICING_FIELDS.contains(&key.as_str()) {
                    let place = format!("{key} for {provider}/{model}");
                    return Err(bad(format!("Invalid pricing field: {place}")));
                }
                if value.as_f64().is_none_or(|value| value < 0.0) {
                    let place = format!("{key} in {provider}/{model}");
                    let rule = "must be non-negative number";
                    return Err(bad(format!("Invalid pricing value for {place}: {rule}")));
                }
            }
        }
    }
    Ok((200, call(database, "updatePricing", &[body])?))
}

fn delete_pricing(database: &Database, params: &Params) -> Answer {
    match (params.get("provider"), params.get("model")) {
        (Some(provider), Some(model)) => {
            call(database, "resetPricing", &[json!(provider), json!(model)])?
        }
        (Some(provider), None) => call(database, "resetPricing", &[json!(provider)])?,
        _ => call(database, "resetAllPricing", &[])?,
    };
    Ok((200, call(database, "getPricing", &[])?))
}

fn proxy_pools(database: &Database, params: &Params) -> Answer {
    let filter = match params.get("isActive") {
        Some("true") => json!({"isActive": true}),
        Some("false") => json!({"isActive": false}),
        _ => json!({}),
    };
    let mut pools = call(database, "getProxyPools", &[filter])?;
    if params.get("includeUsage") == Some("true") {
        let rows = call(database, "getProviderConnections", &[])?;
        for pool in pools.as_array_mut().into_iter().flatten() {
            let rows = rows.as_array().into_iter().flatten();
            let bound = rows.filter(|row| row["providerSpecificData"]["proxyPoolId"] == pool["id"]);
            let bound = bound.count();
            js::set(pool, "boundConnectionCount", json!(bound));
        }
    }
    Ok((200, json!({"proxyPools": pools})))
}

fn by_period(database: &Database, name: &str, params: &Params) -> Answer {
    let period = params.get("period").unwrap_or("7d");
    if !PERIODS.contains(&period) {
        return Err(bad("Invalid period"));
    }
    Ok((200, call(database, name, &[json!(period)])?))
}

/// `parseUsageQuery` (usage/usageQuery.js) with usage/stats and usage/keys.
fn usage_report(database: &Database, name: &str, params: &Params) -> Answer {
    let period = params.get("period").unwrap_or("7d");
    if !PERIODS.contains(&period) {
        return Err(bad("Invalid period"));
    }
    let ids = params.0.iter().filter(|(name, _)| name == "keyId");
    let ids: Vec<&str> = ids.map(|(_, id)| id.as_str()).collect();
    let key_id = match ids[..] {
        [] => Value::Null,
        [id] if !js::trim(id).is_empty() => json!(id),
        _ => return Err(bad("Invalid keyId")),
    };
    let report = call(database, name, &[json!(period), key_id.clone()])?;
    let unknown = report.is_null() || report.as_array().is_some_and(Vec::is_empty);
    if !key_id.is_null() && unknown {
        return Err(missing("Unknown keyId"));
    }
    if name == "getKeyUsage" {
        return Ok((200, json!({"period": period, "keys": report})));
    }
    Ok((200, report))
}

/// usage/request-details/route.js: what was said in a chat never leaves the database.
fn request_details(database: &Database, params: &Params) -> Answer {
    let number = |name: &str, missing: f64| {
        let value = params.get(name).map_or(f64::NAN, js::parse_int);
        if value.is_nan() { missing } else { value }
    };
    let (page, size) = (number("page", 1.0), number("pageSize", 20.0));
    if page < 1.0 {
        return Err(bad("Page must be >= 1"));
    }
    if !(1.0..=100.0).contains(&size) {
        return Err(bad("PageSize must be between 1 and 100"));
    }
    let mut filter = json!({"page": js::number(page), "pageSize": js::number(size)});
    for name in [
        "provider",
        "model",
        "connectionId",
        "status",
        "startDate",
        "endDate",
    ] {
        if let Some(value) = params.get(name) {
            js::set(&mut filter, name, json!(value));
        }
    }
    let mut result = call(database, "getRequestDetails", &[filter])?;
    for detail in result["details"].as_array_mut().into_iter().flatten() {
        for name in ["request", "providerRequest", "providerResponse", "response"] {
            if js::has_own(detail, name) {
                js::set(detail, name, json!({"redacted": true}));
            }
        }
    }
    Ok((200, result))
}

/// usage/providers/route.js: the providers of the saved requests, with their names.
fn used_providers(database: &Database) -> Answer {
    let ids = call(database, "getDistinctProviders", &[])?;
    let nodes = call(database, "getProviderNodes", &[])?;
    let nodes = nodes.as_array().cloned().unwrap_or_default();
    let named = ids.as_array().into_iter().flatten().map(|id| {
        let own = nodes
            .iter()
            .rfind(|node| node["id"] == *id)
            .map(|node| &node["name"]);
        let ui = &provider_ui(id.as_str().unwrap_or_default())["name"];
        let name = [own.unwrap_or(&Value::Null), ui, id];
        let name = name.into_iter().find(|name| js::truthy(name));
        json!({"id": id, "name": name})
    });
    Ok((200, json!({"providers": named.collect::<Vec<_>>()})))
}

fn wrapped(database: &Database, function: &str, name: &str) -> Answer {
    Ok((200, json!({name: call(database, function, &[])?})))
}

fn run(database: &Database, method: &str, uri: &Uri, body: &[u8]) -> (u16, Value) {
    let params = Query::<Vec<(String, String)>>::try_from_uri(uri);
    let params = Params(params.map(|Query(params)| params).unwrap_or_default());
    let path = uri.path().trim_start_matches("/api/");
    let (answer, failure) = match (method, path) {
        ("GET", "settings") => (get_settings(database), "fetch settings"),
        ("GET", path) if path.starts_with("providers/") && path.ends_with("/overrides") => {
            let id = path
                .strip_prefix("providers/")
                .and_then(|value| value.strip_suffix("/overrides"))
                .unwrap_or_default();
            (
                get_provider_overrides(database, id).map(|value| (200, value)),
                "fetch provider overrides",
            )
        }
        ("PUT", path) if path.starts_with("providers/") && path.ends_with("/overrides") => {
            let id = path
                .strip_prefix("providers/")
                .and_then(|value| value.strip_suffix("/overrides"))
                .unwrap_or_default();
            (
                put_provider_overrides(database, id, body).map(|value| (200, value)),
                "update provider overrides",
            )
        }
        ("PATCH", "settings") => (patch_settings(database, body), "update settings"),
        ("GET", "provider-nodes") => (
            wrapped(database, "getProviderNodes", "nodes"),
            "fetch provider nodes",
        ),
        ("GET", "models") => (list_models(database), "fetch models"),
        ("PUT", "models") => (put_model_alias(database, body), "update alias"),
        ("GET", "models/alias") => (
            wrapped(database, "getModelAliases", "aliases"),
            "fetch aliases",
        ),
        ("PUT", "models/alias") => (put_alias(database, body), "update alias"),
        ("DELETE", "models/alias") => (delete_alias(database, &params), "delete alias"),
        ("GET", "models/custom") => (
            wrapped(database, "getCustomModels", "models"),
            "fetch custom models",
        ),
        ("DELETE", "models/custom") => (delete_custom(database, &params), "delete custom model"),
        ("GET", "models/disabled") => (get_disabled(database, &params), "fetch disabled models"),
        ("POST", "models/disabled") => (post_disabled(database, body), "disable models"),
        ("DELETE", "models/disabled") => (delete_disabled(database, &params), "enable models"),
        ("GET", "models/availability") => (availability(database), "fetch model availability"),
        ("POST", "models/availability") => (clear_cooldown(database, body), "clear cooldown"),
        ("GET", "pricing") => (
            call(database, "getPricing", &[]).map(|pricing| (200, pricing)),
            "fetch pricing",
        ),
        ("PATCH", "pricing") => (patch_pricing(database, body), "update pricing"),
        ("DELETE", "pricing") => (delete_pricing(database, &params), "reset pricing"),
        ("GET", "proxy-pools") => (proxy_pools(database, &params), "fetch proxy pools"),
        ("GET", "usage/stats") => (
            usage_report(database, "getUsageStats", &params),
            "fetch usage stats",
        ),
        ("GET", "usage/keys") => (
            usage_report(database, "getKeyUsage", &params),
            "fetch usage stats",
        ),
        ("GET", "usage/chart") => (
            by_period(database, "getChartData", &params),
            "fetch chart data",
        ),
        ("GET", "usage/logs" | "usage/request-logs") => {
            let logs = call(database, "getRecentLogs", &[json!(200)]);
            (logs.map(|logs| (200, logs)), "fetch logs")
        }
        ("GET", "usage/providers") => (used_providers(database), "fetch providers"),
        ("GET", "usage/request-details") => {
            (request_details(database, &params), "fetch request details")
        }
        _ => match (method, path.strip_prefix("providers/")) {
            ("GET", Some(id)) => {
                let answer = connection(database, id);
                let answer = answer.map(|row| (200, json!({"connection": public_connection(row)})));
                (answer, "fetch connection")
            }
            ("PUT", Some(id)) => (put_provider(database, id, body), "update connection"),
            _ => (Err(missing("Not found")), ""),
        },
    };
    finish(answer, failure)
}

pub async fn handle(req: Request) -> Response {
    serve(req, run).await
}
