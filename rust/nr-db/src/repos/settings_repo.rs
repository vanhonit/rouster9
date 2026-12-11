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
    out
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
    let mut next = Value::Null;
    ctx.adapter.transaction(|db| {
        let current = match db.get("SELECT data FROM settings WHERE id = 1", &[])? {
            Some(row) => parse_json(row.get("data").unwrap_or(&Value::Null), &json!({})),
            None => json!({}),
        };
        next = js::spread(&current, updates.unwrap_or(&Value::Null));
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
