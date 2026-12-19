//! Port of `src/lib/db/repos/settingsRepo.js`.
use super::Ctx;
use crate::{
    error::Result,
    helpers::{parse_json, stringify_json},
    js, services,
};
use serde_json::{Value, json};

// settingsRepo.js:4-72
fn defaults_with(env: &dyn services::EnvSource) -> Value {
    // The original reads HEADROOM_URL once at module load.
    let headroom = services::env_or(env, "HEADROOM_URL", "http://localhost:8787");
    let mut d = json!({
        "cloudEnabled": false,
        "tunnelEnabled": false,
        "tunnelUrl": "",
        "tunnelProvider": "cloudflare",
        "tailscaleEnabled": false,
        "tailscaleUrl": "",
        "stickyRoundRobinLimit": 3,
        "providerStrategies": {},
        "quotaVisibility": {},
        "comboStrategy": "fallback",
        "comboStickyRoundRobinLimit": 1,
        "comboStrategies": {},
        "capacityAdapter": {
            "vision": {"enabled": true, "roundRobin": false, "models": []},
            "pdf": {"enabled": false, "roundRobin": false, "models": []},
            "audioInput": {"enabled": true, "roundRobin": false, "models": []},
            "videoInput": {"enabled": false, "roundRobin": false, "models": []}
        },
        "requireLogin": true,
        "requireApiKey": true,
        "tunnelDashboardAccess": true,
        "authMode": "password",
        "ssoType": "oidc",
        "oidcIssuerUrl": "",
        "oidcClientId": "",
        "oidcClientSecret": "",
        "oidcScopes": "openid profile email",
        "oidcLoginLabel": "Sign in with OIDC",
        "samlEntryPoint": "",
        "samlIssuer": "urn:9router:sp",
        "samlCert": "",
        "samlLoginLabel": "Sign in with SAML SSO",
        "samlAttributeEmail": "email",
        "samlAttributeName": "name",
        "enableObservability": false,
        "observabilityMaxRecords": 1000,
        "observabilityBatchSize": 20,
        "observabilityFlushIntervalMs": 5000,
        "observabilityMaxJsonSize": 5,
        "outboundProxyEnabled": false,
        "outboundProxyUrl": "",
        "outboundNoProxy": "",
        "mitmRouterBaseUrl": "http://localhost:20128",
        "dnsToolEnabled": {},
        "rtkEnabled": true,
        "headroomEnabled": false,
        "headroomUrl": "",
        "headroomCompressUserMessages": false,
        "headroomTimeoutMs": 3000,
        "cavemanEnabled": false,
        "cavemanLevel": "full",
        "ponytailEnabled": false,
        "ponytailLevel": "full",
        "customPromptEnabled": false,
        "customPrompt": "",
        // settingsRepo.js:63 (upstream a7a2848f): null until mergeWithDefaults fills it.
        "customPromptConfig": null,
        "reaAllowEnabled": false,
        "pxpipeEnabled": false,
        "pxpipeAutoInstall": true,
        "pxpipeMinChars": 25000,
        "pxpipeTimeoutMs": 15000,
        "providerOverrides": {}
    });
    js::set(&mut d, "headroomUrl", Value::String(headroom));
    js::set(
        &mut d,
        "capacityAdapter",
        json!({
            "vision":{"enabled":true,"roundRobin":false,"models":[]},
            "pdf":{"enabled":false,"roundRobin":false,"models":[]},
            "audioInput":{"enabled":true,"roundRobin":false,"models":[]},
            "videoInput":{"enabled":false,"roundRobin":false,"models":[]}
        }),
    );
    d
}

// settingsRepo.js:74-78, 80-106
fn read_raw(ctx: &Ctx<'_>) -> Result<Value> {
    read_raw_with(&ctx.adapter)
}
fn read_raw_with(adapter: &crate::adapter::Adapter) -> Result<Value> {
    Ok(
        match adapter.get("SELECT data FROM settings WHERE id = 1", &[])? {
            Some(row) => parse_json(row.get("data").unwrap_or(&Value::Null), &json!({})),
            None => json!({}),
        },
    )
}
fn merged(ctx: &Ctx<'_>, raw: &Value) -> Value {
    merged_with(ctx.deps.env.as_ref(), raw)
}
fn merged_with(env: &dyn services::EnvSource, raw: &Value) -> Value {
    let d = defaults_with(env);
    let empty = json!({});
    let mut out = js::spread(&d, if raw.is_null() { &empty } else { raw });
    for key in js::keys(&d) {
        if js::is_undefined(js::get(&out, &key)) {
            let proxy = key == "outboundProxyEnabled"
                && js::get(&out, "outboundProxyUrl")
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty());
            js::set(
                &mut out,
                &key,
                if proxy {
                    Value::Bool(true)
                } else {
                    js::get(&d, &key).clone()
                },
            );
        }
    }
    if let Some(caps) = out
        .get_mut("capacityAdapter")
        .and_then(Value::as_object_mut)
    {
        for entry in caps.values_mut() {
            if let Some(models) = entry.get_mut("models").and_then(Value::as_array_mut) {
                for model in models {
                    if model == "oc/mimo-v2.5-free" {
                        *model = Value::String("oc/mimo-v2.6-flash-free".into());
                    }
                }
            }
        }
    }
    // settingsRepo.js:106-112 (upstream a7a2848f): a config without a `presets` array is
    // rebuilt from the legacy `customPrompt` string; otherwise the active preset's system
    // text is the legacy `customPrompt`.
    let config = js::get(&out, "customPromptConfig");
    let presets_is_array = config.get("presets").is_some_and(Value::is_array);
    if !presets_is_array {
        let legacy = legacy_prompt_config(js::get(&out, "customPrompt"));
        js::set(&mut out, "customPromptConfig", legacy);
    } else {
        let active = js::get(config, "active");
        let system = config
            .get("presets")
            .and_then(Value::as_array)
            .and_then(|presets| {
                presets
                    .iter()
                    .find(|preset| js::get(preset, "name") == active)
                    .map(|preset| js::get(preset, "system"))
            })
            .filter(|system| !system.is_null())
            .cloned()
            .unwrap_or_else(|| Value::String(String::new()));
        js::set(&mut out, "customPrompt", system);
    }
    out
}

/// settingsRepo.js:115-120 `legacyPromptConfig(system)`: a non-string or empty system gives
/// `{active: "", presets: []}`; otherwise one preset named "Default" with no conversation pairs.
fn legacy_prompt_config(system: &Value) -> Value {
    match system.as_str().filter(|system| !system.is_empty()) {
        None => json!({"active": "", "presets": []}),
        Some(system) => json!({
            "active": "Default",
            "presets": [{"name": "Default", "system": system, "pairs": []}]
        }),
    }
}

// settingsRepo.js:81-81
pub fn merge_with_defaults(ctx: &Ctx<'_>, raw: Option<&Value>) -> Result<Value> {
    Ok(merged(ctx, raw.unwrap_or(&Value::Null)))
}
// settingsRepo.js:109-112
pub fn get_settings(ctx: &Ctx<'_>) -> Result<Value> {
    get_settings_with(&ctx.adapter, ctx.deps.env.as_ref())
}

/// The same for module-level code that only holds the adapter (requestDetailsRepo.js:17).
pub fn get_settings_with(
    adapter: &crate::adapter::Adapter,
    env: &dyn services::EnvSource,
) -> Result<Value> {
    Ok(merged_with(env, &read_raw_with(adapter)?))
}
// settingsRepo.js:115-128
pub fn update_settings(ctx: &Ctx<'_>, updates: Option<&Value>) -> Result<Value> {
    // settingsRepo.js:135 `typeof updates.customPrompt` reads a property of `updates`, so an
    // `undefined`/`null` argument throws INSIDE the transaction, after the row read and before
    // any write (the read is observable in the trace; nothing is written).
    let (updates, undefined_arg) = match updates {
        None => (&Value::Null, true),
        Some(updates) => (updates, false),
    };
    let mut next = Value::Null;
    ctx.adapter.transaction(|db| {
        let current = match db.get("SELECT data FROM settings WHERE id = 1", &[])? {
            Some(row) => parse_json(row.get("data").unwrap_or(&Value::Null), &json!({})),
            None => json!({}),
        };
        if updates.is_null() {
            let quoted = if undefined_arg { "undefined" } else { "null" };
            return Err(crate::error::Error::named(
                "TypeError",
                format!("Cannot read properties of {quoted} (reading 'customPrompt')"),
                json!({}),
            ));
        }
        next = js::spread(&current, updates);
        // settingsRepo.js:134-142 (upstream a7a2848f): a legacy client that edits only the
        // active preset's system text updates that preset; with no active preset the string
        // becomes a fresh config. A config present means the legacy string is dropped.
        if js::get(updates, "customPrompt").is_string()
            && !js::truthy(js::get(updates, "customPromptConfig"))
        {
            let config = js::get(&current, "customPromptConfig");
            let active = js::get(config, "active");
            let has_active = config
                .get("presets")
                .and_then(Value::as_array)
                .is_some_and(|presets| {
                    presets.iter().any(|p| js::get(p, "name") == active)
                });
            if has_active {
                let text = js::get(updates, "customPrompt").clone();
                let mut patched = config.clone();
                if let Some(presets) = patched.get_mut("presets").and_then(Value::as_array_mut) {
                    for preset in presets.iter_mut() {
                        if js::get(preset, "name") == active {
                            preset["system"] = text.clone();
                        }
                    }
                }
                js::set(&mut next, "customPromptConfig", patched);
            } else {
                let legacy = legacy_prompt_config(js::get(updates, "customPrompt"));
                js::set(&mut next, "customPromptConfig", legacy);
            }
        }
        if js::truthy(js::get(&next, "customPromptConfig"))
            && let Some(map) = next.as_object_mut()
        {
            map.remove("customPrompt");
        }
        db.run(
            "INSERT INTO settings(id, data) VALUES(1, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            &[stringify_json(&next)],
        )?;
        Ok(())
    })?;
    Ok(merged(ctx, &next))
}
// settingsRepo.js:130-133
pub fn is_cloud_enabled(ctx: &Ctx<'_>) -> Result<Value> {
    Ok(Value::Bool(
        js::get(&get_settings(ctx)?, "cloudEnabled") == &Value::Bool(true),
    ))
}
// settingsRepo.js:135-143
pub fn get_cloud_url(ctx: &Ctx<'_>) -> Result<Value> {
    let settings = get_settings(ctx)?;
    for value in [
        js::get(&settings, "cloudUrl").clone(),
        ctx.deps
            .env
            .var("CLOUD_URL")
            .map(Value::String)
            .unwrap_or(Value::Null),
        ctx.deps
            .env
            .var("NEXT_PUBLIC_CLOUD_URL")
            .map(Value::String)
            .unwrap_or(Value::Null),
    ] {
        if js::truthy(&value) {
            return Ok(value);
        }
    }
    Ok(Value::String(String::new()))
}
// settingsRepo.js:145-147
pub fn export_settings(ctx: &Ctx<'_>) -> Result<Value> {
    read_raw(ctx)
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let arg = |i: usize| args.get(i).filter(|v| !js::is_undefined(v));
    Some(match name {
        "mergeWithDefaults" => merge_with_defaults(ctx, arg(0)),
        "getSettings" => get_settings(ctx),
        "updateSettings" => update_settings(ctx, arg(0)),
        "isCloudEnabled" => is_cloud_enabled(ctx),
        "getCloudUrl" => get_cloud_url(ctx),
        "exportSettings" => export_settings(ctx),
        _ => return None,
    })
}
