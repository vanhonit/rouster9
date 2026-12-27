//! Pre-core services of the app-side chat handler (ADR-046), ported from the source over one
//! injected database seam. Every repository read goes through [`Db::call`] by its JS name.
#![forbid(unsafe_code)]

pub mod bypass;

use nr_db::repos::key_limits;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use url::Url;

/// The front door's repository call by name (`Database::call`).
pub trait Db {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String>;
}

/// `getKeyAccessContext` (src/sse/services/keyAccess.js:105-122): a restricted key, or any key that
/// is expired or over its limit.
#[derive(Debug, Clone)]
pub struct KeyAccessContext {
    pub key_id: Value,
    pub key_name: Value,
    pub allow: Vec<Value>,
    restricted: bool,
    denied: Option<Denied>,
    sets: Option<AllowSets>,
}

#[derive(Debug, Clone, Default)]
struct AllowSets {
    combos: HashSet<String>,
    models: HashSet<String>,
    providers: HashSet<String>,
}

/// A key-access denial: the handler builds `errorResponse(403, message)` from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    pub status: i64,
    pub message: String,
    pub warn: String,
    /// Set for an expired key or a reached limit, whose answer has its own shape.
    pub limit: Option<LimitRefusal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitRefusal {
    pub error_type: &'static str,
    pub code: &'static str,
    pub retry_after_sec: Option<i64>,
}

impl Denied {
    /// `keyLimitResponse` (keyAccess.js:69-74) as the handler carries answers; `None` for a
    /// denied model, which is a plain `errorResponse`.
    pub fn limit_response(&self) -> Option<Value> {
        let limit = self.limit.as_ref()?;
        let mut headers = vec![
            json!(["access-control-allow-origin", "*"]),
            json!(["content-type", "application/json"]),
            json!(["x-should-retry", "false"]),
        ];
        if let Some(seconds) = limit.retry_after_sec {
            headers.push(json!(["retry-after", seconds.to_string()]));
        }
        let error = json!({
            "type": limit.error_type, "code": limit.code, "message": self.message,
        });
        Some(json!({
            "status": self.status,
            "headers": headers,
            "body": {"type": "error", "error": error},
        }))
    }
}

// src/sse/services/model.js:7-10
const LOCAL_PROVIDER_ALIASES: [(&str, &str); 2] = [
    ("xmtp", "xiaomi-tokenplan"),
    ("xiaomi-tokenplan", "xiaomi-tokenplan"),
];

// open-sse/services/model.js:20-22
const BUILTIN_MODEL_ALIASES: [(&str, &str); 1] = [("grok-build", "gcli/grok-build")];

// src/sse/services/model.js:49-65: the three compatible node types, in the source's order.
const NODE_TYPES: [&str; 3] = [
    "openai-compatible",
    "anthropic-compatible",
    "custom-embedding",
];

const FORBIDDEN: i64 = 403;

/// Prefix of an error that marks a JS behavior the port does not model (never a database error).
pub const UNSUPPORTED_PREFIX: &str = "unsupported:";

/// Own property names of `Object.prototype` (Node 24): a plain-object table lookup finds them.
const OBJECT_PROTOTYPE_KEYS: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "constructor",
];

// src/lib/localDb.js getSettings
pub fn get_settings(db: &mut dyn Db) -> Result<Value, String> {
    db.call("getSettings", &[])
}

/// Port of auth.js `selectProviderCredentials` (src/sse/services/auth.js:45-267). Network quota
/// recovery (`recoverCodexRateLimitLocks`), the Antigravity quota cache and the azure
/// deployment pool live outside this seam. `now_ms` is the JS `Date.now()` the statements
/// read, so probes pin it — the same contract as `check_and_refresh_token`; the shared
/// model-lock ports read their pinned clock from `RUST_ANYTHING_NOW_MS` and the probe keeps it
/// at the same instant.
pub fn get_provider_credentials(
    db: &mut dyn Db,
    provider: &str,
    exclude: Option<&Value>,
    model: Option<&str>,
    options: &Value,
    now_ms: f64,
) -> Result<Value, String> {
    let catalog = nr_xlate_shared::catalog::Catalog::load().map_err(|e| e.to_string())?;
    let provider_id = catalog
        .provider_by_id_or_alias(provider)
        .map(|p| p.id.clone())
        .unwrap_or_else(|| provider.to_owned());
    if catalog
        .provider_by_id(&provider_id)
        .is_some_and(|p| p.no_auth)
    {
        return Ok(
            json!({"id":"noauth","connectionName":"Public","isActive":true,"accessToken":"public","providerSpecificData":{"connectionProxyEnabled":false,"connectionProxyUrl":"","connectionNoProxy":"","connectionProxyPoolId":null,"vercelRelayUrl":"","strictProxy":false}}),
        );
    }
    // auth.js:46-52: the exclude list normalized to a set — the front-door seam passes its
    // BTreeSet as an array so retries preserve every account already tried — plus the preferred
    // id, the requested model and the required auth type.
    let excluded: HashSet<&str> = match exclude {
        Some(Value::Array(ids)) => ids.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(id)) => HashSet::from([id.as_str()]),
        _ => HashSet::new(),
    };
    let preferred = options.get("preferredConnectionId").and_then(Value::as_str);
    let requested_model = options
        .get("requestedModel")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .or(model);
    let required = options.get("authType").and_then(Value::as_str);
    // auth.js:92-95
    let all = db.call(
        "getProviderConnections",
        &[json!({"provider":provider_id,"isActive":true})],
    )?;
    let connections: Vec<Value> = all
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| required.is_none_or(|a| c.get("authType").and_then(Value::as_str) == Some(a)))
        .collect();
    // auth.js:98-101
    if connections.is_empty() {
        return Ok(Value::Null);
    }
    // auth.js:111-132: filter out model-locked, excluded, and codex-not-enabled connections.
    // (The log.debug lines carry no observable output through this seam.)
    let model_value = model.map_or(Value::Null, |m| json!(m));
    let mut available = Vec::new();
    for c in &connections {
        // auth.js:112
        if c.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| excluded.contains(id))
        {
            continue;
        }
        // auth.js:113
        if nr_xlate_shared::services_account_fallback::is_model_lock_active(
            c.clone(),
            model_value.clone(),
        )?
        .as_bool()
        .unwrap_or(false)
        {
            continue;
        }
        // auth.js:119-120
        if provider_id == "codex" {
            let enabled = c
                .get("providerSpecificData")
                .and_then(|x| x.get("enabledModels"))
                .and_then(Value::as_array);
            if let Some(xs) = enabled
                && !xs.is_empty()
                && requested_model.is_some_and(|m| !xs.iter().any(|x| x.as_str() == Some(m)))
            {
                continue;
            }
        }
        available.push(c.clone());
    }
    // auth.js:144-170: no account available — report the earliest lock for retry timing.
    if available.is_empty() {
        // auth.js:146
        let mut locked_conns = Vec::new();
        for c in &connections {
            if nr_xlate_shared::services_account_fallback::is_model_lock_active(
                c.clone(),
                model_value.clone(),
            )?
            .as_bool()
            .unwrap_or(false)
            {
                locked_conns.push(c.clone());
            }
        }
        // auth.js:147: getEarliestModelLockUntil per connection, falsy results dropped.
        let mut expiries = Vec::new();
        for c in &locked_conns {
            if let Value::String(until) =
                nr_xlate_shared::services_account_fallback::get_earliest_model_lock_until(
                    c.clone(),
                )?
            {
                expiries.push(until);
            }
        }
        // auth.js:156: `expiries.sort()[0] || null` — the JS default lexicographic string sort.
        expiries.sort();
        if let Some(earliest) = expiries.first().filter(|text| !text.is_empty()) {
            // auth.js:158, 164-165: the error fields read the FIRST locked connection, which is
            // not necessarily the one holding the earliest expiry.
            let earliest_conn = locked_conns.first();
            let last_error = earliest_conn
                .and_then(|c| c.get("lastError"))
                .filter(|value| nr_jsw::truthy(value))
                .cloned()
                .unwrap_or(Value::Null);
            let last_error_code = earliest_conn
                .and_then(|c| c.get("errorCode"))
                .filter(|value| nr_jsw::truthy(value))
                .cloned()
                .unwrap_or(Value::Null);
            // auth.js:159, 163: formatRetryAfter(earliest).
            let retry_after_human =
                nr_xlate_shared::services_account_fallback::format_retry_after(json!(earliest))?;
            return Ok(json!({
                "allRateLimited": true,
                "retryAfter": earliest,
                "retryAfterHuman": retry_after_human,
                "lastError": last_error,
                "lastErrorCode": last_error_code,
            }));
        }
        // auth.js:169
        return Ok(Value::Null);
    }
    let settings = db.call("getSettings", &[])?;
    let override_cfg = settings
        .get("providerStrategies")
        .and_then(|x| x.get(&provider_id));
    let strategy = override_cfg
        .and_then(|x| x.get("fallbackStrategy"))
        .and_then(Value::as_str)
        .or_else(|| settings.get("fallbackStrategy").and_then(Value::as_str))
        .unwrap_or("fill-first");
    let mut picked = if preferred.is_some() {
        available
            .iter()
            .find(|c| c.get("id").and_then(Value::as_str) == preferred)
            .cloned()
    } else {
        None
    };
    if picked.is_none() && strategy == "round-robin" {
        let current = available
            .iter()
            .filter(|c| c.get("lastUsedAt").and_then(Value::as_str).is_some())
            .max_by_key(|c| c.get("lastUsedAt").and_then(Value::as_str).unwrap_or(""))
            .cloned();
        if let Some(current) = current {
            let count = current
                .get("consecutiveUseCount")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let limit = override_cfg
                .and_then(|x| x.get("stickyRoundRobinLimit"))
                .and_then(Value::as_i64)
                .or_else(|| {
                    settings
                        .get("stickyRoundRobinLimit")
                        .and_then(Value::as_i64)
                })
                .unwrap_or(3);
            if count < limit {
                db.call(
                    "updateProviderConnection",
                    &[
                        current["id"].clone(),
                        // auth.js:205-208: `new Date().toISOString()` on the pinned clock.
                        json!({"lastUsedAt": iso_of_ms(now_ms as i64), "consecutiveUseCount": count + 1}),
                    ],
                )?;
                picked = Some(current);
            }
        }
        if picked.is_none() {
            available.sort_by(|a, b| {
                let a_used = a.get("lastUsedAt").and_then(Value::as_str);
                let b_used = b.get("lastUsedAt").and_then(Value::as_str);
                match (a_used, b_used) {
                    (None, None) => a
                        .get("priority")
                        .and_then(Value::as_i64)
                        .unwrap_or(999)
                        .cmp(&b.get("priority").and_then(Value::as_i64).unwrap_or(999)),
                    (None, Some(_)) => std::cmp::Ordering::Less,
                    (Some(_), None) => std::cmp::Ordering::Greater,
                    (Some(a_used), Some(b_used)) => a_used.cmp(b_used),
                }
            });
            picked = available.first().cloned();
            if let Some(c) = picked.as_ref() {
                db.call(
                    "updateProviderConnection",
                    &[
                        c["id"].clone(),
                        // auth.js:221-224: `new Date().toISOString()` on the pinned clock.
                        json!({"lastUsedAt":iso_of_ms(now_ms as i64),"consecutiveUseCount":1}),
                    ],
                )?;
            }
        }
    }
    let c = picked.unwrap_or_else(|| available[0].clone());
    let mut pdata = c
        .get("providerSpecificData")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(o) = pdata.as_object_mut() {
        o.insert("connectionProxyEnabled".into(), json!(false));
        o.insert("connectionProxyUrl".into(), json!(""));
        o.insert("connectionNoProxy".into(), json!(""));
        o.insert("connectionProxyPoolId".into(), Value::Null);
        o.insert("vercelRelayUrl".into(), json!(""));
        o.insert("strictProxy".into(), json!(false));
    }
    let mut out = Map::new();
    for k in [
        "authType",
        "apiKey",
        "accessToken",
        "refreshToken",
        "idToken",
        "expiresAt",
        "expiresIn",
        "lastRefreshAt",
        "projectId",
    ] {
        if let Some(v) = c.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    out.insert(
        "connectionName".into(),
        c.get("displayName")
            .or_else(|| c.get("name"))
            .or_else(|| c.get("email"))
            .or_else(|| c.get("id"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    out.insert("providerSpecificData".into(), pdata);
    out.insert("connectionId".into(), c["id"].clone());
    out.insert("availableAccountCount".into(), json!(available.len()));
    out.insert("_connection".into(), c);
    Ok(Value::Object(out))
}

pub fn select_provider_credentials(
    db: &mut dyn Db,
    provider: &str,
    exclude: Option<&Value>,
    model: Option<&str>,
    options: &Value,
    now_ms: f64,
) -> Result<Value, String> {
    get_provider_credentials(db, provider, exclude, model, options, now_ms)
}

// src/sse/services/auth.js:384-398
pub fn extract_api_key(headers: &Value) -> Option<String> {
    if let Some(auth) = header(headers, "authorization")
        && let Some(rest) = auth.strip_prefix("Bearer ")
    {
        return Some(rest.to_owned());
    }
    header(headers, "x-api-key").filter(|value| !value.is_empty())
}

// src/sse/services/auth.js:403-406
pub fn is_valid_api_key(db: &mut dyn Db, key: Option<&str>) -> Result<Value, String> {
    let Some(key) = key.filter(|key| !key.is_empty()) else {
        return Ok(Value::Bool(false));
    };
    db.call("validateApiKey", &[Value::String(key.to_owned())])
}

// src/sse/services/keyAccess.js:48-62
pub fn extract_client_api_key(headers: &Value, url: &str) -> Option<String> {
    if let Some(auth) = header(headers, "authorization")
        && let Some(rest) = auth.strip_prefix("Bearer ")
    {
        return Some(rest.to_owned());
    }
    if let Some(value) = header(headers, "x-api-key").filter(|value| !value.is_empty()) {
        return Some(value);
    }
    if let Some(value) = header(headers, "x-goog-api-key").filter(|value| !value.is_empty()) {
        return Some(value);
    }
    let parsed = Url::parse(url).ok()?;
    let key = parsed
        .query_pairs()
        .find(|(name, _)| name == "key")
        .map(|(_, value)| value.into_owned());
    key.filter(|value| !value.is_empty())
}

/// `checkKeyLimits` (keyAccess.js:77-96): 401 for an expired key, 429 for one over its limit.
fn check_key_limits(
    db: &mut dyn Db,
    record: &Value,
    name: &str,
    now_ms: i64,
) -> Result<Option<Denied>, String> {
    let expires_at = &record["expiresAt"];
    if key_limits::is_key_expired(record, now_ms as f64) {
        let expires_at = js_string(expires_at);
        return Ok(Some(Denied {
            status: 401,
            message: format!("API key \"{name}\" expired at {expires_at}."),
            warn: format!("key-limits: key \"{name}\" expired at {expires_at}"),
            limit: Some(LimitRefusal {
                error_type: "authentication_error",
                code: "key_expired",
                retry_after_sec: None,
            }),
        }));
    }
    let limit = &record["limit"];
    if !nr_jsw::truthy(limit) {
        return Ok(None);
    }
    let args = [record["key"].clone(), limit["reset"].clone(), json!(now_ms)];
    let usage = db.call("getApiKeyPeriodUsage", &args)?;
    let status = key_limits::key_limit_status(record, &usage, now_ms);
    if status["blocked"] != true {
        return Ok(None);
    }
    let kind = limit["type"].as_str().unwrap_or("usd");
    let amount =
        |value: &Value| key_limits::format_limit_amount(kind, value.as_f64().unwrap_or_default());
    let period = match limit["reset"].as_str() {
        None | Some("never") => "total",
        Some(reset) => reset,
    };
    let (used, value) = (amount(&status["used"]), amount(&limit["value"]));
    let resets_at = status["resetsAt"].as_str();
    let tail = resets_at.map_or_else(
        || "Raise the limit in the dashboard to continue.".to_owned(),
        |at| format!("Resets at {at}."),
    );
    Ok(Some(Denied {
        status: 429,
        message: format!(
            "API key \"{name}\" reached its {period} limit of {value} ({used} used). {tail}"
        ),
        warn: format!("key-limits: key \"{name}\" used {used} of its {period} limit {value}"),
        limit: Some(LimitRefusal {
            error_type: "rate_limit_error",
            code: "quota_exceeded",
            retry_after_sec: resets_at
                .and_then(nr_db::js::parse_iso_ms)
                .map(|at| ((at - now_ms) as f64 / 1000.0).ceil().max(1.0) as i64),
        }),
    }))
}

// src/sse/services/keyAccess.js:105-122
pub fn get_key_access_context(
    db: &mut dyn Db,
    headers: &Value,
    url: &str,
    now_ms: i64,
) -> Result<Option<KeyAccessContext>, String> {
    let Some(key) = extract_client_api_key(headers, url) else {
        return Ok(None);
    };
    let record = db.call("getApiKeyByKey", &[Value::String(key)])?;
    if record.is_null() {
        return Ok(None);
    }
    let id = record.get("id").cloned().unwrap_or(Value::Null);
    let name = record
        .get("name")
        .filter(|name| nr_jsw::truthy(name))
        .cloned()
        .unwrap_or_else(|| id.clone());
    let denied = check_key_limits(db, &record, &js_string(&name), now_ms)?;
    let access = &record["access"];
    let restricted = nr_jsw::truthy(&access["restricted"]);
    if !restricted && denied.is_none() {
        return Ok(None);
    }
    let allow = match access.get("allow") {
        Some(Value::Array(entries)) => entries.clone(),
        _ => Vec::new(),
    };
    Ok(Some(KeyAccessContext {
        key_id: id,
        key_name: name,
        allow,
        restricted,
        denied,
        sets: None,
    }))
}

// src/shared/constants/keyAccess.js:22-24
pub fn key_access_denied_message(requested: &str) -> String {
    format!("This API key is not allowed to use model \"{requested}\"")
}

// src/sse/services/keyAccess.js:113-116
pub fn key_access_denied_response(ctx: &KeyAccessContext, requested: &str) -> Denied {
    Denied {
        status: FORBIDDEN,
        message: key_access_denied_message(requested),
        warn: format!(
            "key-access: key \"{}\" denied \"{requested}\"",
            js_string(&ctx.key_name)
        ),
        limit: None,
    }
}

// src/sse/services/keyAccess.js:123-131
pub fn enforce_key_access(
    db: &mut dyn Db,
    ctx: Option<&mut KeyAccessContext>,
    requested: &Value,
) -> Result<Option<Denied>, String> {
    let Some(ctx) = ctx else {
        return Ok(None);
    };
    if let Some(denied) = &ctx.denied {
        return Ok(Some(denied.clone()));
    }
    if !ctx.restricted {
        return Ok(None);
    }
    let Some(text) = requested.as_str().filter(|text| !text.is_empty()) else {
        // String(requested ?? "")
        let label = if requested.is_null() {
            String::new()
        } else {
            js_string(requested)
        };
        return Ok(Some(key_access_denied_response(ctx, &label)));
    };
    let sets = allow_sets(db, ctx)?;
    let combo_models = get_combo_models(db, text)?;
    let allowed = if combo_models.is_some() {
        sets.combos.contains(&text.to_lowercase())
    } else {
        is_model_string_allowed(db, &sets, text)?
    };
    Ok((!allowed).then(|| key_access_denied_response(ctx, text)))
}

/// `enforceKeyAccessResolved` (src/sse/services/keyAccess.js:190-199): the gate of the endpoints
/// that serve one provider and model (embeddings, transcription). `provider` and `model` are what
/// `getModelInfo` answered for `requested`; a target that cannot be read is refused.
pub fn enforce_key_access_resolved(
    db: &mut dyn Db,
    ctx: Option<&mut KeyAccessContext>,
    requested: &str,
    provider: &str,
    model: &str,
) -> Result<Option<Denied>, String> {
    let Some(ctx) = ctx else {
        return Ok(None);
    };
    if let Some(denied) = &ctx.denied {
        return Ok(Some(denied.clone()));
    }
    if !ctx.restricted {
        return Ok(None);
    }
    let label = match (requested, provider) {
        ("", "") => String::new(),
        ("", provider) => format!("{provider}/{model}"),
        (requested, _) => requested.to_owned(),
    };
    if provider.is_empty() || model.is_empty() {
        return Ok(Some(key_access_denied_response(ctx, &label)));
    }
    let sets = allow_sets(db, ctx)?;
    let allowed = sets
        .models
        .contains(&canonical_model(&json!(provider), &json!(model)));
    Ok((!allowed).then(|| key_access_denied_response(ctx, &label)))
}

/// `enforceKeyAccessProvider` (src/sse/services/keyAccess.js:198-208): the gate of web search and
/// web fetch, where the provider is the model.
pub fn enforce_key_access_provider(
    db: &mut dyn Db,
    ctx: Option<&mut KeyAccessContext>,
    requested: &str,
    is_combo: bool,
) -> Result<Option<Denied>, String> {
    let Some(ctx) = ctx else {
        return Ok(None);
    };
    if let Some(denied) = &ctx.denied {
        return Ok(Some(denied.clone()));
    }
    if !ctx.restricted {
        return Ok(None);
    }
    let sets = allow_sets(db, ctx)?;
    let allowed = if is_combo {
        sets.combos.contains(&requested.to_lowercase())
    } else {
        let provider = resolve_provider_id(requested).to_lowercase();
        sets.providers.contains(&provider)
    };
    Ok((!allowed).then(|| key_access_denied_response(ctx, requested)))
}

/// Filter the models endpoint with the same canonical allow sets used for chat.
/// A restricted key may see a combo independently of its constituent models.
pub fn filter_models_list_for_key(
    db: &mut dyn Db,
    ctx: Option<&mut KeyAccessContext>,
    list: Vec<Value>,
) -> Result<Vec<Value>, String> {
    let Some(ctx) = ctx.filter(|ctx| ctx.restricted) else {
        return Ok(list);
    };
    let sets = allow_sets(db, ctx)?;
    let mut filtered = Vec::new();
    for entry in list {
        let Some(id) = entry["id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let allowed = if entry["owned_by"] == "combo" {
            sets.combos.contains(&id.to_lowercase())
        } else {
            let info = get_model_info(db, id)?;
            let provider = &info["provider"];
            nr_jsw::truthy(provider)
                && if matches!(entry["kind"].as_str(), Some("webSearch" | "webFetch")) {
                    sets.providers.contains(&js_string(provider).to_lowercase())
                } else {
                    sets.models
                        .contains(&canonical_model(provider, &info["model"]))
                }
        };
        if allowed {
            filtered.push(entry);
        }
    }
    Ok(filtered)
}

// src/sse/services/keyAccess.js:86-103
fn allow_sets(db: &mut dyn Db, ctx: &mut KeyAccessContext) -> Result<AllowSets, String> {
    if let Some(sets) = &ctx.sets {
        return Ok(sets.clone());
    }
    let combos = db.call("getCombos", &[])?;
    let mut combo_names = HashSet::new();
    for combo in combos.as_array().map(Vec::as_slice).unwrap_or_default() {
        combo_names.insert(js_string(combo.get("name").unwrap_or(&Value::Null)).to_lowercase());
    }
    let mut sets = AllowSets::default();
    for entry in ctx.allow.clone() {
        let key = js_string(&entry).to_lowercase();
        if combo_names.contains(&key) {
            sets.combos.insert(key);
            continue;
        }
        let entry_text = js_string(&entry);
        let info = get_model_info(db, &entry_text)?;
        let provider = info.get("provider").unwrap_or(&Value::Null);
        let model = info.get("model").unwrap_or(&Value::Null);
        if nr_jsw::truthy(provider) && nr_jsw::truthy(model) {
            sets.models.insert(canonical_model(provider, model));
        }
        if !entry_text.contains('/') {
            sets.providers
                .insert(resolve_provider_id(&entry_text).to_lowercase());
        }
    }
    ctx.sets = Some(sets.clone());
    Ok(sets)
}

// src/sse/services/keyAccess.js:105-111
fn is_model_string_allowed(
    db: &mut dyn Db,
    sets: &AllowSets,
    requested: &str,
) -> Result<bool, String> {
    let info = get_model_info(db, requested)?;
    let provider = info.get("provider").unwrap_or(&Value::Null);
    if !nr_jsw::truthy(provider) {
        return Ok(sets.combos.contains(&requested.to_lowercase()));
    }
    let model = info.get("model").unwrap_or(&Value::Null);
    Ok(sets.models.contains(&canonical_model(provider, model)))
}

// src/sse/services/keyAccess.js:43
fn canonical_model(provider: &Value, model: &Value) -> String {
    format!("{}/{}", js_string(provider), js_string(model)).to_lowercase()
}

// src/sse/services/model.js:85-94
pub fn get_combo_models(db: &mut dyn Db, model: &str) -> Result<Option<Value>, String> {
    if model.contains('/') {
        return Ok(None);
    }
    let combo = db.call("getComboByName", &[Value::String(model.to_owned())])?;
    let models = combo.get("models").unwrap_or(&Value::Null);
    if nr_jsw::truthy(&combo) && nr_jsw::truthy(models) && js_length(models) > 0.0 {
        return Ok(Some(models.clone()));
    }
    Ok(None)
}

// src/sse/services/model.js:19-25
fn parse_model(model: &str) -> Result<Value, String> {
    let mut parsed = nr_xlate_shared::services_model::parse_model(Value::String(model.to_owned()))?;
    // open-sse/services/model.js:28 and src/sse/services/model.js:21 index plain objects: an
    // `Object.prototype` member name as the provider part resolves to a function or an object
    // there, which no JSON answer can carry. Refuse it so the caller defers to the original.
    if let Some(alias) = parsed.get("providerAlias").and_then(Value::as_str)
        && OBJECT_PROTOTYPE_KEYS.contains(&alias)
    {
        return Err(format!(
            "{UNSUPPORTED_PREFIX} Object.prototype provider alias {alias}"
        ));
    }
    let local = parsed
        .get("providerAlias")
        .and_then(Value::as_str)
        .and_then(|alias| LOCAL_PROVIDER_ALIASES.iter().find(|(key, _)| *key == alias))
        .map(|(_, provider)| *provider);
    if let Some(provider) = local
        && let Some(object) = parsed.as_object_mut()
    {
        object.insert("provider".into(), Value::String(provider.to_owned()));
    }
    Ok(parsed)
}

// src/sse/services/model.js:12-17
fn is_reserved_prefix(prefix: &Value) -> Result<bool, String> {
    let Some(prefix) = prefix.as_str() else {
        return Ok(false);
    };
    if LOCAL_PROVIDER_ALIASES.iter().any(|(key, _)| *key == prefix) {
        return Ok(true);
    }
    let catalog = nr_xlate_shared::catalog::Catalog::load().map_err(|error| error.to_string())?;
    let reserved = catalog.providers().iter().any(|provider| {
        provider.id == prefix || provider.aliases.iter().any(|alias| alias == prefix)
    });
    Ok(reserved)
}

// src/sse/services/model.js:38-79
pub fn get_model_info(db: &mut dyn Db, model: &str) -> Result<Value, String> {
    let parsed = parse_model(model)?;
    let parsed_model = parsed.get("model").cloned().unwrap_or(Value::Null);
    if !nr_jsw::truthy(parsed.get("isAlias").unwrap_or(&Value::Null)) {
        let prefix = parsed.get("providerAlias").cloned().unwrap_or(Value::Null);
        if !is_reserved_prefix(&prefix)? {
            for kind in NODE_TYPES {
                let nodes = db.call("getProviderNodes", &[json!({ "type": kind })])?;
                let matched = nodes.as_array().and_then(|nodes| {
                    nodes
                        .iter()
                        .find(|node| node.get("prefix") == Some(&prefix))
                });
                if let Some(node) = matched {
                    let id = node.get("id").cloned().unwrap_or(Value::Null);
                    return Ok(json!({ "provider": id, "model": parsed_model }));
                }
            }
        }
        let provider = parsed.get("provider").cloned().unwrap_or(Value::Null);
        return Ok(json!({ "provider": provider, "model": parsed_model }));
    }
    let combo = db.call("getComboByName", std::slice::from_ref(&parsed_model))?;
    if nr_jsw::truthy(&combo) {
        return Ok(json!({ "provider": null, "model": parsed_model }));
    }
    let info = get_model_info_core(db, model)?;
    fallback_to_claude_oauth(db, info)
}

// open-sse/services/model.js:94-122 with the aliases getter of src/sse/services/model.js:77
fn get_model_info_core(db: &mut dyn Db, model: &str) -> Result<Value, String> {
    let parsed = nr_xlate_shared::services_model::parse_model(Value::String(model.to_owned()))?;
    let parsed_model = parsed.get("model").cloned().unwrap_or(Value::Null);
    if !nr_jsw::truthy(parsed.get("isAlias").unwrap_or(&Value::Null)) {
        let provider = parsed.get("provider").cloned().unwrap_or(Value::Null);
        return Ok(json!({ "provider": provider, "model": parsed_model }));
    }
    let aliases = db.call("getModelAliases", &[])?;
    let resolved = nr_xlate_shared::services_model::resolve_model_alias_from_map(
        parsed_model.clone(),
        aliases,
    )?;
    if nr_jsw::truthy(&resolved) {
        return Ok(resolved);
    }
    let builtin: serde_json::Map<String, Value> = BUILTIN_MODEL_ALIASES
        .iter()
        .map(|(alias, target)| ((*alias).to_owned(), Value::String((*target).to_owned())))
        .collect();
    let resolved = nr_xlate_shared::services_model::resolve_model_alias_from_map(
        parsed_model.clone(),
        Value::Object(builtin),
    )?;
    if nr_jsw::truthy(&resolved) {
        return Ok(resolved);
    }
    let provider = infer_provider_from_model_name(&parsed_model);
    Ok(json!({ "provider": provider, "model": parsed_model }))
}

// open-sse/services/model.js:125-159: MODEL_PREFIX_PROVIDERS, first match wins, fallback openai.
pub fn infer_provider_from_model_name(model: &Value) -> &'static str {
    if !nr_jsw::truthy(model) {
        return "openai";
    }
    let name = js_string(model).to_lowercase();
    let starts = |prefix: &str| name.starts_with(prefix);
    if name == "codex-auto-review" {
        return "codex";
    }
    if starts("gpt-5.")
        || starts("gpt-6.")
        || starts("gpt-6-")
        || starts("gpt-daybreak-")
        || starts("gpt-reserve")
    {
        return "codex";
    }
    if starts("claude-") {
        return "anthropic";
    }
    if is_bedrock_profile(&name) {
        return "bedrock";
    }
    if starts("gemini-") {
        return "gemini";
    }
    if starts("gpt-") {
        return "openai";
    }
    if starts("o1") || starts("o3") || starts("o4") {
        return "openai";
    }
    if starts("deepseek-") {
        return "openrouter";
    }
    "openai"
}

// open-sse/services/model.js: /^(us|eu|ap|global)\.(anthropic|meta|amazon|mistral|xai)\./
fn is_bedrock_profile(name: &str) -> bool {
    let Some((region, rest)) = name.split_once('.') else {
        return false;
    };
    let Some((vendor, _)) = rest.split_once('.') else {
        return false;
    };
    ["us", "eu", "ap", "global"].contains(&region)
        && ["anthropic", "meta", "amazon", "mistral", "xai"].contains(&vendor)
}

// src/sse/services/model.js:101-107
fn fallback_to_claude_oauth(db: &mut dyn Db, info: Value) -> Result<Value, String> {
    if info.get("provider").and_then(Value::as_str) != Some("anthropic") {
        return Ok(info);
    }
    if has_active(db, "anthropic")? {
        return Ok(info);
    }
    if !has_active(db, "claude")? {
        return Ok(info);
    }
    let mut info = info;
    if let Some(object) = info.as_object_mut() {
        object.insert("provider".into(), Value::String("claude".into()));
    }
    Ok(info)
}

// src/sse/services/model.js:103-104
fn has_active(db: &mut dyn Db, provider: &str) -> Result<bool, String> {
    let connections = db.call(
        "getProviderConnections",
        &[json!({ "provider": provider, "isActive": true })],
    )?;
    Ok(js_length(&connections) > 0.0)
}

// src/shared/constants/providers.js:114-127: the first AI_PROVIDERS entry whose alias or id matches.
pub fn resolve_provider_id(alias_or_id: &str) -> String {
    let Ok(catalog) = nr_xlate_shared::catalog::Catalog::load() else {
        return alias_or_id.to_owned();
    };
    catalog
        .ui_providers()
        .iter()
        .find(|provider| {
            provider.alias.as_deref() == Some(alias_or_id) || provider.id == alias_or_id
        })
        .map_or_else(|| alias_or_id.to_owned(), |provider| provider.id.clone())
}

/// `Headers.get(name)`: case-insensitive; the front door hands lowercase names.
fn header(headers: &Value, name: &str) -> Option<String> {
    headers.as_object().and_then(|object| {
        object
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .and_then(|(_, value)| value.as_str().map(str::to_owned))
    })
}

/// `String(value)` for the JSON values the services see.
fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => nr_jsw::number_to_string(number.as_f64().unwrap_or(f64::NAN)),
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `x.length` of an array or a string (UTF-16 units); anything else has none.
fn js_length(value: &Value) -> f64 {
    match value {
        Value::Array(items) => items.len() as f64,
        Value::String(text) => text.encode_utf16().count() as f64,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoDb;
    impl Db for NoDb {
        fn call(&mut self, _: &str, _: &[Value]) -> Result<Value, String> {
            Ok(Value::Null)
        }
    }

    #[test]
    fn bearer_then_x_api_key() {
        assert_eq!(
            extract_api_key(&json!({"authorization": "Bearer k1"})),
            Some("k1".into())
        );
        assert_eq!(
            extract_api_key(&json!({"authorization": "bearer k1"})),
            None
        );
        assert_eq!(extract_api_key(&json!({"authorization": "Bearer"})), None);
        assert_eq!(
            extract_api_key(&json!({"x-api-key": "k2"})),
            Some("k2".into())
        );
        assert_eq!(extract_api_key(&json!({"x-api-key": ""})), None);
    }

    #[test]
    fn client_key_reads_goog_and_query() {
        assert_eq!(
            extract_client_api_key(&json!({"x-goog-api-key": "g"}), "http://h/v1"),
            Some("g".into())
        );
        assert_eq!(
            extract_client_api_key(&json!({}), "http://h/v1?key=a+b&key=c"),
            Some("a b".into())
        );
        assert_eq!(extract_client_api_key(&json!({}), "/v1?key=q"), None);
    }

    #[test]
    fn inference_rules_in_order() {
        let cases = [
            ("codex-auto-review", "codex"),
            ("GPT-5.1", "codex"),
            ("gpt-6-x", "codex"),
            ("gpt-4o", "openai"),
            ("claude-x", "anthropic"),
            ("us.anthropic.claude", "bedrock"),
            ("us.other.claude", "openai"),
            ("gemini-2", "gemini"),
            ("o3-mini", "openai"),
            ("deepseek-chat", "openrouter"),
            ("llama", "openai"),
        ];
        for (name, provider) in cases {
            assert_eq!(
                infer_provider_from_model_name(&json!(name)),
                provider,
                "{name}"
            );
        }
    }

    #[test]
    fn builtin_alias_and_inference_without_db() {
        let mut db = NoDb;
        let info = get_model_info(&mut db, "gpt-4o").expect("model info");
        assert_eq!(info, json!({"provider": "openai", "model": "gpt-4o"}));
        let info = get_model_info(&mut db, "grok-build").expect("model info");
        assert_eq!(info["model"], "grok-build");
    }

    #[test]
    fn denial_names_only_the_request() {
        let ctx = KeyAccessContext {
            key_id: json!("i"),
            key_name: json!("n"),
            allow: vec![],
            restricted: true,
            denied: None,
            sets: None,
        };
        let denied = key_access_denied_response(&ctx, "x");
        assert_eq!(denied.status, 403);
        assert_eq!(
            denied.message,
            "This API key is not allowed to use model \"x\""
        );
        assert_eq!(denied.warn, "key-access: key \"n\" denied \"x\"");
    }

    #[test]
    fn non_string_request_is_denied() {
        let mut db = NoDb;
        let mut ctx = KeyAccessContext {
            key_id: json!("i"),
            key_name: json!("n"),
            allow: vec![],
            restricted: true,
            denied: None,
            sets: None,
        };
        let denied = enforce_key_access(&mut db, Some(&mut ctx), &json!(null)).expect("call");
        assert_eq!(
            denied.map(|d| d.message),
            Some(key_access_denied_message(""))
        );
        let denied = enforce_key_access(&mut db, Some(&mut ctx), &json!(5)).expect("call");
        assert_eq!(
            denied.map(|d| d.message),
            Some(key_access_denied_message("5"))
        );
    }
}

// ─── F4e: proactive token refresh (src/sse/services/tokenRefresh.js:229-329) ─────────────────

/// `open-sse/services/tokenRefresh.js:47`.
pub const TOKEN_EXPIRY_BUFFER_MS: f64 = 5.0 * 60.0 * 1000.0;

/// The two loader-seam refresh clients `checkAndRefreshToken` calls. The F4e harness swaps
/// `refreshProviderCredentials` (`open-sse/services/oauthCredentialManager.js`) and
/// `refreshCopilotToken` (`open-sse/services/tokenRefresh.js`) with recorders that pop a
/// scenario queue, so implementations record the same `refresh-loader` rows the JS loader does.
pub trait RefreshClients {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        credentials: &Value,
    ) -> Result<Option<Value>, String>;
    fn refresh_copilot_token(&mut self, token: &Value) -> Option<Value>;
}

fn prop(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

/// `x || y || z` over JSON values: the first truthy wins, `null` stands in for `undefined`.
fn js_or(values: &[&Value]) -> Value {
    values
        .iter()
        .find(|value| nr_jsw::truthy(value))
        .map_or(Value::Null, |value| (*value).clone())
}

/// Property assignment like JS: existing keys keep their position; a `null` result mirrors a
/// `JSON.stringify`-dropped `undefined` property, so the key is removed.
fn js_set(target: &mut Value, key: &str, value: Value) {
    if let Some(object) = target.as_object_mut() {
        if value.is_null() {
            object.shift_remove(key);
        } else {
            object.insert(key.to_owned(), value);
        }
    }
}

/// `{...source}` for the plain objects the services pass around.
fn spread_into(source: &Value, target: &mut Map<String, Value>) {
    if let Some(object) = source.as_object() {
        for (key, value) in object {
            target.insert(key.clone(), value.clone());
        }
    }
}

/// `new Date(x).getTime()`: finite epoch milliseconds, `None` for an invalid date (NaN).
pub fn js_date_get_time(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => js_date_parse_ms(text),
        _ => None,
    }
}

/// `Date.parse` of the UTC ISO timestamps the app stores (`toISOString` output); anything
/// else parses to NaN in the original, so `None`.
fn js_date_parse_ms(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (date, time) = text.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let time = time.strip_suffix('Z').unwrap_or(time);
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let clock = time_parts.next().unwrap_or("0");
    let (second, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let second: i64 = second.parse().ok()?;
    let millis: i64 = if fraction.is_empty() {
        0
    } else {
        let digits: String = fraction.chars().take(3).collect();
        format!("{digits:0<3}").parse().ok()?
    };
    Some(
        ((days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second) * 1_000
            + millis) as f64,
    )
}

/// `Date.parse(value)`; non-strings parse to NaN here, matching the stored shapes.
fn js_date_parse(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => js_date_parse_ms(text),
        _ => None,
    }
}

/// `latest?.lastRefreshAt || ""` — a falsy property becomes the empty string.
fn or_empty(value: &Value) -> String {
    if nr_jsw::truthy(value) {
        js_string(value)
    } else {
        String::new()
    }
}

// Howard Hinnant's days_from_civil/civil_from_days, the same calendar the seam already uses.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// `new Date(ms).toISOString()` — UTC with millisecond precision, like the source's stamps.
fn iso_of_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    let day_secs = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        day_secs / 3600,
        (day_secs / 60) % 60,
        day_secs % 60
    )
}

/// `src/sse/services/tokenRefresh.js:99-101`: `toExpiresAt(expiresIn)`.
fn to_expires_at(expires_in: &Value, now_ms: f64) -> String {
    iso_of_ms((now_ms + nr_jsw::to_number(expires_in) * 1000.0) as i64)
}

/// `src/sse/services/tokenRefresh.js:103-108`: `normalizeExpiresAt(expiresAt)`.
fn normalize_expires_at(expires_at: &Value) -> Option<String> {
    let ms = js_date_get_time(expires_at)?;
    Some(iso_of_ms(ms as i64))
}

/// `open-sse/services/tokenRefresh.js:60-65`. The value only feeds the info log line in
/// `checkAndRefreshToken`, but the port keeps the statement; the table is the same
/// registry-derived `REFRESH_LEAD_MS` that `should_refresh_credentials` reads.
fn get_refresh_lead_ms(provider: &str) -> f64 {
    match provider {
        "kimi" | "kimi-coding" | "antigravity" | "grok-cli" => 300_000.0,
        "minimax-code" | "minimax-code-global" | "codex" => 600_000.0,
        "claude" => 14_400_000.0,
        "iflow" => 86_400_000.0,
        _ => TOKEN_EXPIRY_BUFFER_MS,
    }
}

/// `src/sse/services/tokenRefresh.js:115-117`.
fn needs_project_id(provider: &str) -> bool {
    provider == "antigravity" || provider == "gemini-cli"
}

/// `src/sse/services/tokenRefresh.js:128-155`: the eager branch needs the projectId service,
/// which lives outside this seam; probes run with `EAGER_PROJECT_ID_REFRESH` unset.
fn refresh_project_id(provider: &str, connection_id: &Value, access_token: &Value) {
    if !needs_project_id(provider)
        || !nr_jsw::truthy(connection_id)
        || !nr_jsw::truthy(access_token)
    {
        return;
    }
    let eager = std::env::var("EAGER_PROJECT_ID_REFRESH")
        .map(|value| value == "true")
        .unwrap_or(false);
    if eager {
        // invalidateProjectId + getProjectIdForConnection stay with the Node app.
    }
}

/// Port of `src/sse/services/tokenRefresh.js:167-215` (`updateProviderCredentials`): only the
/// fields present in `newCredentials` are written, with the expiresIn/expiresAt normalization
/// and the providerSpecificData/copilot merges. Repository failures are swallowed into
/// `false`, exactly like the source's try/catch.
pub fn update_provider_credentials(
    db: &mut dyn Db,
    connection_id: &Value,
    new_credentials: &Value,
    now_ms: f64,
) -> bool {
    let mut updates = Map::new();
    for key in [
        "accessToken",
        "refreshToken",
        "apiKey",
        "idToken",
        "lastRefreshAt",
    ] {
        let value = prop(new_credentials, key);
        if nr_jsw::truthy(&value) {
            updates.insert(key.to_owned(), value);
        }
    }
    if nr_jsw::truthy(&prop(new_credentials, "expiresAt")) {
        updates.insert("expiresAt".into(), prop(new_credentials, "expiresAt"));
    }
    if nr_jsw::truthy(&prop(new_credentials, "expiresIn")) {
        updates.insert(
            "expiresAt".into(),
            Value::String(to_expires_at(&prop(new_credentials, "expiresIn"), now_ms)),
        );
        updates.insert("expiresIn".into(), prop(new_credentials, "expiresIn"));
    } else if nr_jsw::truthy(&prop(new_credentials, "expiresAt"))
        && let Some(expires_at) = normalize_expires_at(&prop(new_credentials, "expiresAt"))
    {
        let expires_in = js_date_get_time(&Value::String(expires_at.clone()))
            .map_or(1.0, |ms| ((ms - now_ms) / 1000.0).floor().max(1.0));
        updates.insert("expiresAt".into(), Value::String(expires_at));
        updates.insert("expiresIn".into(), json!(expires_in as i64));
    }
    if nr_jsw::truthy(&prop(new_credentials, "providerSpecificData")) {
        let mut merged = Map::new();
        spread_into(
            &prop(new_credentials, "existingProviderSpecificData"),
            &mut merged,
        );
        spread_into(&prop(new_credentials, "providerSpecificData"), &mut merged);
        updates.insert("providerSpecificData".into(), Value::Object(merged));
    }
    if nr_jsw::truthy(&prop(new_credentials, "copilotToken"))
        || nr_jsw::truthy(&prop(new_credentials, "copilotTokenExpiresAt"))
    {
        let mut merged = Map::new();
        if let Some(existing) = updates
            .get("providerSpecificData")
            .filter(|value| nr_jsw::truthy(value))
        {
            spread_into(existing, &mut merged);
        } else {
            spread_into(
                &prop(new_credentials, "existingProviderSpecificData"),
                &mut merged,
            );
        }
        if nr_jsw::truthy(&prop(new_credentials, "copilotToken")) {
            merged.insert("copilotToken".into(), prop(new_credentials, "copilotToken"));
        }
        if nr_jsw::truthy(&prop(new_credentials, "copilotTokenExpiresAt")) {
            merged.insert(
                "copilotTokenExpiresAt".into(),
                prop(new_credentials, "copilotTokenExpiresAt"),
            );
        }
        updates.insert("providerSpecificData".into(), Value::Object(merged));
    }
    if nr_jsw::truthy(&prop(new_credentials, "projectId")) {
        updates.insert("projectId".into(), prop(new_credentials, "projectId"));
    }

    db.call(
        "updateProviderConnection",
        &[connection_id.clone(), Value::Object(updates)],
    )
    .map(|result| nr_jsw::truthy(&result))
    .unwrap_or(false)
}

/// Port of `src/sse/services/tokenRefresh.js:229-329` (`checkAndRefreshToken`): DB-newer token
/// adoption, the force option, the `shouldRefreshCredentials` gate, refresh-and-merge through
/// the loader seam, and the GitHub Copilot expiry branch with its top-level `copilotToken`.
/// `now_ms` is the JS `Date.now()` the statements read, so probes can pin the clock.
pub fn check_and_refresh_token(
    db: &mut dyn Db,
    clients: &mut dyn RefreshClients,
    provider: &str,
    credentials: &Value,
    options: &Value,
    now_ms: f64,
) -> Result<Value, String> {
    let mut creds = match credentials {
        Value::Object(entries) => Value::Object(entries.clone()),
        _ => json!({}),
    };
    if !nr_jsw::truthy(&prop(&creds, "connectionId")) {
        let id = prop(&creds, "id");
        if nr_jsw::truthy(&id) {
            js_set(&mut creds, "connectionId", id);
        }
    }

    // Adopt latest DB tokens: OpenAI rotates the refresh token on every refresh, and
    // refreshing with a stale snapshot (reuse) revokes the whole session → account logout.
    let connection_id = prop(&creds, "connectionId");
    if nr_jsw::truthy(&connection_id) {
        let latest = db
            .call(
                "getProviderConnectionById",
                std::slice::from_ref(&connection_id),
            )
            .unwrap_or(Value::Null);
        let latest_refresh_ms =
            js_date_parse(&Value::String(or_empty(&prop(&latest, "lastRefreshAt"))));
        let creds_refresh_ms =
            js_date_parse(&Value::String(or_empty(&prop(&creds, "lastRefreshAt"))));
        let db_is_newer = match (latest_refresh_ms, creds_refresh_ms) {
            (Some(latest), Some(creds_ms)) => latest > creds_ms,
            (Some(_), None) => true,
            _ => false,
        };
        let latest_refresh_token = prop(&latest, "refreshToken");
        if db_is_newer
            && nr_jsw::truthy(&latest_refresh_token)
            && latest_refresh_token != prop(&creds, "refreshToken")
        {
            let access_token =
                js_or(&[&prop(&latest, "accessToken"), &prop(&creds, "accessToken")]);
            let expires_at = js_or(&[
                &prop(&latest, "expiresAt"),
                &prop(&latest, "tokenExpiresAt"),
                &prop(&creds, "expiresAt"),
            ]);
            let last_refresh_at = js_or(&[
                &prop(&latest, "lastRefreshAt"),
                &prop(&creds, "lastRefreshAt"),
            ]);
            js_set(&mut creds, "refreshToken", latest_refresh_token.clone());
            js_set(&mut creds, "accessToken", access_token);
            js_set(&mut creds, "expiresAt", expires_at);
            js_set(&mut creds, "lastRefreshAt", last_refresh_at);
        }
    }

    let force = prop(options, "force") == Value::Bool(true);

    // ── 1. Regular access-token expiry ────────────────────────────────────────
    let gated = !force
        && !nr_jsw::truthy(
            &nr_xlate_shared::services_oauth_credential_manager::should_refresh_credentials(
                Value::String(provider.to_owned()),
                creds.clone(),
                Some(json!(now_ms)),
            )?,
        );
    if !gated {
        // expiresIn/refreshLead only feed the info log line of the source.
        let expires_at = if nr_jsw::truthy(&prop(&creds, "expiresAt")) {
            js_date_get_time(&prop(&creds, "expiresAt"))
        } else {
            None
        };
        let _remaining = expires_at.map(|ms| ms - now_ms);
        let _refresh_lead = get_refresh_lead_ms(provider);

        let new_creds = clients.refresh_provider_credentials(provider, &creds)?;
        let new_creds = new_creds.unwrap_or(Value::Null);
        let has_fresh = ["accessToken", "apiKey", "copilotToken"]
            .iter()
            .any(|key| nr_jsw::truthy(&prop(&new_creds, key)));
        if has_fresh {
            let mut merged = Map::new();
            spread_into(&new_creds, &mut merged);
            merged.insert(
                "existingProviderSpecificData".into(),
                prop(&creds, "providerSpecificData"),
            );

            // Persist to DB (failures are logged and swallowed in the source).
            let _ = update_provider_credentials(
                db,
                &prop(&creds, "connectionId"),
                &Value::Object(merged),
                now_ms,
            );

            let expires_at = if nr_jsw::truthy(&prop(&new_creds, "expiresIn")) {
                Value::String(to_expires_at(&prop(&new_creds, "expiresIn"), now_ms))
            } else {
                js_or(&[
                    &normalize_expires_at(&prop(&new_creds, "expiresAt"))
                        .map_or(Value::Null, Value::String),
                    &prop(&new_creds, "expiresAt"),
                    &prop(&creds, "expiresAt"),
                ])
            };
            let provider_specific = if nr_jsw::truthy(&prop(&new_creds, "providerSpecificData")) {
                let mut both = Map::new();
                spread_into(&prop(&creds, "providerSpecificData"), &mut both);
                spread_into(&prop(&new_creds, "providerSpecificData"), &mut both);
                Value::Object(both)
            } else {
                prop(&creds, "providerSpecificData")
            };

            // creds = { ...creds, ...newCreds, expiresAt, providerSpecificData }
            let mut next = Map::new();
            spread_into(&creds, &mut next);
            spread_into(&new_creds, &mut next);
            let mut next = Value::Object(next);
            js_set(&mut next, "expiresAt", expires_at);
            js_set(&mut next, "providerSpecificData", provider_specific);
            creds = next;

            // Non-blocking: refresh projectId with the new access token.
            refresh_project_id(
                provider,
                &prop(&creds, "connectionId"),
                &prop(&creds, "accessToken"),
            );
        }
    }

    // ── 2. GitHub Copilot token expiry ────────────────────────────────────────
    if provider == "github" {
        let specific = prop(&creds, "providerSpecificData");
        let copilot_token = prop(&specific, "copilotToken");
        let copilot_expires_at = if nr_jsw::truthy(&prop(&specific, "copilotTokenExpiresAt")) {
            nr_jsw::to_number(&prop(&specific, "copilotTokenExpiresAt")) * 1000.0
        } else {
            0.0
        };
        let remaining = copilot_expires_at - now_ms;
        if !nr_jsw::truthy(&copilot_token) || remaining < TOKEN_EXPIRY_BUFFER_MS {
            let copilot_result = clients
                .refresh_copilot_token(&prop(&creds, "accessToken"))
                .filter(nr_jsw::truthy);
            if let Some(result) = copilot_result {
                let mut updated_specific = Value::Object(Map::new());
                if let Some(map) = updated_specific.as_object_mut() {
                    spread_into(&specific, map);
                }
                js_set(
                    &mut updated_specific,
                    "copilotToken",
                    prop(&result, "token"),
                );
                js_set(
                    &mut updated_specific,
                    "copilotTokenExpiresAt",
                    prop(&result, "expiresAt"),
                );

                let _ = update_provider_credentials(
                    db,
                    &prop(&creds, "connectionId"),
                    &json!({ "providerSpecificData": updated_specific }),
                    now_ms,
                );

                js_set(&mut creds, "providerSpecificData", updated_specific);
                js_set(&mut creds, "copilotToken", prop(&result, "token"));
            }
        }
    }

    Ok(creds)
}

// ─── F4f: account state (src/sse/services/auth.js:14-21, 269-379) ──────────────

/// The console the ported statements print to. `warn` receives the `log.warn("AUTH", …)` line
/// with the wall-clock `[HH:MM:SS] ` prefix already stripped (logger.js formatTime() is local
/// time, not contract — the F4f harness strips the same prefix on the Node side); `error`
/// receives a raw `console.error` line.
pub trait LogSink {
    fn warn(&mut self, line: &str);
    fn error(&mut self, line: &str);
}

// src/sse/services/auth.js:14
const GITHUB_MONTHLY_USAGE_LIMIT: &str = "you've reached your additional usage limit for your plan";

/// `String.prototype.slice(0, n)` in UTF-16 code units (auth.js:308, 321).
fn js_slice_end(text: &str, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().take(end).collect();
    String::from_utf16(&units).unwrap_or_default()
}

/// `Math.round(x)` (auth.js:322): halves round toward +Infinity.
fn js_math_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A JS number as JSON: integral values stay integers on the wire (serde would emit `2000.0`
/// where `JSON.stringify(2000)` writes `2000`; NaN becomes null in both).
fn js_json_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9.007_199_254_740_991e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// The JSON number of the shared-ports encoding (`number()` in services_account_fallback.rs):
/// NaN/±Infinity ride as `{"$num": …}` objects; plain numbers pass through.
fn js_number_of(value: &Value) -> f64 {
    match value {
        Value::Object(object) => match object.get("$num").and_then(Value::as_str) {
            Some("NaN") => f64::NAN,
            Some("Infinity") => f64::INFINITY,
            Some("-Infinity") => f64::NEG_INFINITY,
            Some("-0") => -0.0,
            _ => nr_jsw::to_number(value),
        },
        _ => nr_jsw::to_number(value),
    }
}

/// `(getUTCFullYear(), getUTCMonth() + 1, getUTCDate())` of an epoch-ms instant — the month is
/// already 1-based, i.e. the JS `getUTCMonth() + 1` that rolls over at 12.
fn civil_from_ms(ms: f64) -> (i64, i64, i64) {
    let secs = (ms as i64).div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}

// src/sse/services/auth.js:14-21
fn github_monthly_reset_ms(
    status: &Value,
    error_text: &Value,
    provider: &Value,
    now_ms: f64,
) -> Option<f64> {
    // if (resolveProviderId(provider) !== "github" || Number(status) !== 402) return null;
    let provider_id = provider.as_str().map(resolve_provider_id);
    if provider_id.as_deref() != Some("github") || nr_jsw::to_number(status) != 402.0 {
        return None;
    }
    // if (!String(errorText || "").toLowerCase().includes(GITHUB_MONTHLY_USAGE_LIMIT)) return null;
    let text = if nr_jsw::truthy(error_text) {
        js_string(error_text)
    } else {
        String::new()
    };
    if !text.to_lowercase().contains(GITHUB_MONTHLY_USAGE_LIMIT) {
        return None;
    }
    // const now = new Date();
    // return Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1);
    let (year, month, _) = civil_from_ms(now_ms);
    let year = year + month.div_euclid(12);
    let month1 = month.rem_euclid(12) + 1;
    Some(days_from_civil(year, month1, 1) as f64 * 86_400_000.0)
}

// src/sse/services/auth.js:279-329
#[allow(clippy::too_many_arguments)]
pub fn mark_account_unavailable(
    db: &mut dyn Db,
    sink: &mut dyn LogSink,
    connection_id: &Value,
    status: &Value,
    error_text: &Value,
    provider: &Value,
    model: &Value,
    resets_at_ms: &Value,
    now_ms: f64,
) -> Result<Value, String> {
    // if (!connectionId || connectionId === "noauth") return { shouldFallback: false, cooldownMs: 0 };
    if !nr_jsw::truthy(connection_id) || connection_id.as_str() == Some("noauth") {
        return Ok(json!({ "shouldFallback": false, "cooldownMs": 0 }));
    }
    // const connections = await getProviderConnections({ provider });
    let connections = db.call("getProviderConnections", &[json!({ "provider": provider })])?;
    // const conn = connections.find(c => c.id === connectionId);
    let conn = connections
        .as_array()
        .and_then(|list| list.iter().find(|c| c.get("id") == Some(connection_id)))
        .cloned();
    // const backoffLevel = conn?.backoffLevel || 0;
    let backoff_level = conn
        .as_ref()
        .and_then(|c| c.get("backoffLevel"))
        .filter(|level| nr_jsw::truthy(level))
        .cloned()
        .unwrap_or_else(|| json!(0));
    // const githubResetAtMs = githubMonthlyResetMs(status, errorText, provider);
    let github_reset_at_ms =
        github_monthly_reset_ms(status, error_text, provider, now_ms).filter(|ms| *ms != 0.0);
    // Provider-specific precise cooldown (e.g. codex usage_limit_reached resets_at) overrides backoff
    let cooldown_ms;
    let new_backoff_level: Option<Value>;
    if let Some(reset) = github_reset_at_ms {
        // cooldownMs = githubResetAtMs - Date.now(); newBackoffLevel = 0;
        cooldown_ms = reset - now_ms;
        new_backoff_level = Some(json!(0));
    } else if nr_jsw::truthy(resets_at_ms) && nr_jsw::to_number(resets_at_ms) > now_ms {
        // Antigravity quota API and Anthropic's unified 5h/7d windows provide an
        // exact reset. Do not truncate those to the generic 30-minute cap.
        let provider_id = provider
            .as_str()
            .map(resolve_provider_id)
            .map_or(Value::Null, Value::String);
        let delta = nr_jsw::to_number(resets_at_ms) - now_ms;
        cooldown_ms = if provider_id.as_str() == Some("antigravity")
            || provider_id.as_str() == Some("claude")
        {
            delta
        } else {
            delta.min(nr_xlate_consts::MAX_RATE_LIMIT_COOLDOWN_MS as f64)
        };
        new_backoff_level = Some(json!(0));
    } else {
        let checked = nr_xlate_shared::services_account_fallback::check_fallback_error(
            status.clone(),
            error_text.clone(),
            backoff_level.clone(),
            provider
                .as_str()
                .map(resolve_provider_id)
                .map_or(Value::Null, Value::String),
        )?;
        if !checked
            .get("shouldFallback")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(json!({ "shouldFallback": false, "cooldownMs": 0 }));
        }
        cooldown_ms = js_number_of(checked.get("cooldownMs").unwrap_or(&Value::Null));
        new_backoff_level = checked
            .get("newBackoffLevel")
            .cloned()
            .filter(|level| !level.is_null());
    }
    // const reason = typeof errorText === "string" ? errorText.slice(0, 200) : "Provider error";
    let reason = match error_text {
        Value::String(text) => js_slice_end(text, 200),
        _ => "Provider error".to_owned(),
    };
    // const lockUpdate = buildModelLockUpdate(githubResetAtMs ? null : model, cooldownMs);
    let lock_model = if github_reset_at_ms.is_some() {
        Value::Null
    } else {
        model.clone()
    };
    let lock_update = nr_xlate_shared::services_account_fallback::build_model_lock_update(
        lock_model,
        js_json_number(cooldown_ms),
    )?;
    // await updateProviderConnection(connectionId, {
    //   ...lockUpdate, testStatus: "unavailable", lastError: reason, errorCode: status,
    //   lastErrorAt: new Date().toISOString(), backoffLevel: newBackoffLevel ?? backoffLevel
    // });
    let mut patch = Map::new();
    spread_into(&lock_update, &mut patch);
    patch.insert("testStatus".into(), json!("unavailable"));
    patch.insert("lastError".into(), Value::String(reason.clone()));
    patch.insert("errorCode".into(), status.clone());
    patch.insert(
        "lastErrorAt".into(),
        Value::String(iso_of_ms(now_ms as i64)),
    );
    patch.insert(
        "backoffLevel".into(),
        js_json_number(nr_jsw::to_number(
            new_backoff_level.as_ref().unwrap_or(&backoff_level),
        )),
    );
    db.call(
        "updateProviderConnection",
        &[connection_id.clone(), Value::Object(patch)],
    )?;
    // const lockKey = Object.keys(lockUpdate)[0];
    let lock_key = lock_update
        .as_object()
        .and_then(|object| object.keys().next())
        .cloned()
        .unwrap_or_default();
    // const connName = conn?.displayName || conn?.name || conn?.email || connectionId.slice(0, 8);
    let conn_name = conn
        .as_ref()
        .and_then(|c| c.get("displayName"))
        .filter(|name| nr_jsw::truthy(name))
        .or_else(|| {
            conn.as_ref()
                .and_then(|c| c.get("name"))
                .filter(|name| nr_jsw::truthy(name))
        })
        .or_else(|| {
            conn.as_ref()
                .and_then(|c| c.get("email"))
                .filter(|name| nr_jsw::truthy(name))
        })
        .map(js_string)
        .unwrap_or_else(|| match connection_id {
            Value::String(text) => js_slice_end(text, 8),
            other => js_string(other),
        });
    // log.warn("AUTH", `${connName} locked ${lockKey} for ${Math.round(cooldownMs / 1000)}s [${status}]`);
    let seconds = js_math_round(cooldown_ms / 1000.0);
    sink.warn(&format!(
        "⚠️  [AUTH] {conn_name} locked {lock_key} for {}s [{}]",
        nr_jsw::number_to_string(seconds),
        js_string(status),
    ));
    // if (provider && status && reason) {
    //   console.error(`❌ ${provider} [${status}]: ${reason}`);
    // }
    if nr_jsw::truthy(provider) && nr_jsw::truthy(status) && !reason.is_empty() {
        sink.error(&format!(
            "❌ {} [{}]: {}",
            js_string(provider),
            js_string(status),
            reason
        ));
    }
    // return { shouldFallback: true, cooldownMs };
    Ok(json!({ "shouldFallback": true, "cooldownMs": js_json_number(cooldown_ms) }))
}

// src/sse/services/auth.js:340-379
pub fn clear_account_error(
    db: &mut dyn Db,
    _sink: &mut dyn LogSink, // the source logs nothing on this path; kept for seam symmetry
    connection_id: &Value,
    current_connection: &Value,
    model: &Value,
    now_ms: f64,
) -> Result<Value, String> {
    // if (!connectionId || connectionId === "noauth") return;
    if !nr_jsw::truthy(connection_id) || connection_id.as_str() == Some("noauth") {
        return Ok(Value::Null);
    }
    // const conn = currentConnection._connection || currentConnection;
    let conn = current_connection
        .get("_connection")
        .filter(|value| nr_jsw::truthy(value))
        .unwrap_or(current_connection);
    let now = now_ms;
    // const allLockKeys = Object.keys(conn).filter(k => k.startsWith("modelLock_"));
    let Some(object) = conn.as_object() else {
        return Err("TypeError: Cannot convert undefined or null to object".into());
    };
    let all_lock_keys: Vec<String> = object
        .keys()
        .filter(|key| key.starts_with("modelLock_"))
        .cloned()
        .collect();
    // if (!conn.testStatus && !conn.lastError && allLockKeys.length === 0) return;
    if !nr_jsw::truthy(&prop(conn, "testStatus"))
        && !nr_jsw::truthy(&prop(conn, "lastError"))
        && all_lock_keys.is_empty()
    {
        return Ok(Value::Null);
    }
    // Keys to clear: current model's lock + all expired locks
    let model_key = format!("modelLock_{}", js_string(model));
    let keys_to_clear: Vec<String> = all_lock_keys
        .iter()
        .filter(|key| {
            let key = *key;
            // if (model && k === `modelLock_${model}`) return true;  // succeeded model
            // if (model && k === "modelLock___all") return true;     // account-level lock
            if nr_jsw::truthy(model) && (*key == model_key || *key == "modelLock___all") {
                return true;
            }
            let expiry = object.get(key).cloned().unwrap_or(Value::Null);
            // const expiry = conn[k];
            // return expiry && new Date(expiry).getTime() <= now;    // expired
            nr_jsw::truthy(&expiry) && js_date_get_time(&expiry).is_some_and(|ms| ms <= now)
        })
        .cloned()
        .collect();
    // if (keysToClear.length === 0 && conn.testStatus !== "unavailable" && !conn.lastError) return;
    if keys_to_clear.is_empty()
        && object.get("testStatus").and_then(Value::as_str) != Some("unavailable")
        && !nr_jsw::truthy(&prop(conn, "lastError"))
    {
        return Ok(Value::Null);
    }
    // Check if any active locks remain after clearing
    let remaining_active_locks = all_lock_keys
        .iter()
        .filter(|key| {
            let key = *key;
            // if (keysToClear.includes(k)) return false;
            if keys_to_clear.contains(key) {
                return false;
            }
            let expiry = object.get(key).cloned().unwrap_or(Value::Null);
            // return expiry && new Date(expiry).getTime() > now;
            nr_jsw::truthy(&expiry) && js_date_get_time(&expiry).is_some_and(|ms| ms > now)
        })
        .count();
    // const clearObj = Object.fromEntries(keysToClear.map(k => [k, null]));
    let mut clear_obj = Map::new();
    for key in &keys_to_clear {
        clear_obj.insert(key.clone(), Value::Null);
    }
    // Only reset error state if no active locks remain
    if remaining_active_locks == 0 {
        clear_obj.insert("testStatus".into(), json!("active"));
        clear_obj.insert("lastError".into(), Value::Null);
        clear_obj.insert("errorCode".into(), Value::Null);
        clear_obj.insert("lastErrorAt".into(), Value::Null);
        clear_obj.insert("backoffLevel".into(), json!(0));
    }
    // await updateProviderConnection(connectionId, clearObj);
    db.call(
        "updateProviderConnection",
        &[connection_id.clone(), Value::Object(clear_obj)],
    )?;
    Ok(Value::Null)
}

#[cfg(test)]
mod refresh_tests;

#[cfg(test)]
mod account_state_tests;

#[cfg(test)]
mod credentials_tests;
