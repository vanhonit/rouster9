//! Port of `src/lib/db/repos/pricingRepo.js`.

use super::Ctx;
use crate::error::Result;
use crate::helpers::{kv_clear, kv_get_all, parse_json, stringify_json};
use crate::js;
use serde_json::{Map, Value, json};
use std::sync::{Mutex, OnceLock};

const CACHE_TTL_MS: i64 = 5000;
static CACHE: OnceLock<Mutex<(Option<Value>, i64)>> = OnceLock::new();
fn cache() -> &'static Mutex<(Option<Value>, i64)> {
    CACHE.get_or_init(|| Mutex::new((None, 0)))
}
fn invalidate() {
    if let Ok(mut cache) = cache().lock() {
        *cache = (None, 0);
    }
}
fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or_else(js::undefined)
}
fn user_pricing(ctx: &Ctx<'_>) -> Result<Value> {
    let value = kv_get_all(&ctx.adapter, "pricing")?;
    Ok(value)
}

fn parsed_object(value: &Value) -> Value {
    let parsed = parse_json(value, &json!({}));
    if js::truthy(&parsed) {
        parsed
    } else {
        json!({})
    }
}

fn property(value: &Value, key: &str) -> Value {
    if let Some(object) = value.as_object() {
        return object.get(key).cloned().unwrap_or_else(js::undefined);
    }
    if let Some(array) = value.as_array() {
        if key == "length" {
            return Value::from(array.len() as i64);
        }
        return key
            .parse::<usize>()
            .ok()
            .and_then(|index| array.get(index).cloned())
            .unwrap_or_else(js::undefined);
    }
    if let Value::String(string) = value {
        if key == "length" {
            return Value::from(string.encode_utf16().count() as i64);
        }
        return key
            .parse::<usize>()
            .ok()
            .and_then(|index| string.chars().nth(index))
            .map(|character| Value::String(character.to_string()))
            .unwrap_or_else(js::undefined);
    }
    js::undefined()
}

// pricingRepo.js:20 `cache.value && cache.expiresAt > now`: the cached value while it is
// valid. The lock is released before the caller goes on: `get_pricing` takes it again to
// store a fresh value, and the mutex is not re-entrant.
fn cached_value(now: i64) -> Option<Value> {
    let cache = cache().lock().ok()?;
    let (value, expires_at) = &*cache;
    if value.is_some() && *expires_at > now {
        return value.clone();
    }
    None
}

// pricingRepo.js:18-49
fn get_pricing(ctx: &Ctx<'_>) -> Result<Value> {
    let now = ctx.clock.date_now();
    if let Some(value) = cached_value(now) {
        return Ok(value);
    }
    let user = user_pricing(ctx)?;
    let base = ctx.deps.pricing.provider_pricing();
    let mut merged = Map::new();
    for (provider, models) in js::entries(&base) {
        let mut provider_models = js::spread(&json!({}), &models);
        if let Some(user_models) = user.as_object().and_then(|v| v.get(&provider)) {
            for (model, pricing) in js::entries(user_models) {
                let value = js::get(&provider_models, &model).clone();
                js::set(
                    &mut provider_models,
                    &model,
                    if js::truthy(&value) {
                        js::spread(&value, &pricing)
                    } else {
                        pricing
                    },
                );
            }
        }
        merged.insert(provider, provider_models);
    }
    for (provider, models) in js::entries(&user) {
        if !merged.contains_key(&provider) {
            merged.insert(provider, js::spread(&json!({}), &models));
        } else {
            for (model, pricing) in js::entries(&models) {
                if !js::truthy(js::get(
                    merged.get(&provider).unwrap_or(&Value::Null),
                    &model,
                )) {
                    let _ = merged.get_mut(&provider).is_some_and(|target| {
                        js::set(target, &model, pricing.clone());
                        true
                    });
                }
            }
        }
    }
    let result = Value::Object(merged);
    if let Ok(mut c) = cache().lock() {
        *c = (Some(result.clone()), now + CACHE_TTL_MS);
    }
    Ok(result)
}

// pricingRepo.js:51-66
pub fn get_pricing_for_model(ctx: &Ctx<'_>, provider: &Value, model: &Value) -> Result<Value> {
    if js::is_undefined(model) || !js::truthy(model) {
        return Ok(Value::Null);
    }
    let user = user_pricing(ctx)?;
    let provider_is_truthy = js::truthy(provider);
    // `userPricing[provider]?.[model]`: the arguments as property keys.
    let provider_key = js::to_string(provider);
    let model_key = js::to_string(model);
    if let Some(value) = provider_is_truthy
        .then(|| {
            user.as_object()
                .and_then(|v| v.get(&provider_key))
                .map(|v| property(v, &model_key))
                .filter(js::truthy)
        })
        .flatten()
    {
        return Ok(value);
    }
    let static_prices = ctx.deps.pricing.provider_pricing();
    if let Some(value) = provider_is_truthy
        .then(|| {
            static_prices
                .as_object()
                .and_then(|v| v.get(&provider_key))
                .map(|v| property(v, &model_key))
                .filter(js::truthy)
        })
        .flatten()
    {
        return Ok(value);
    }
    // The fakes receive the raw arguments, as the original passes them.
    let catalog = if ctx.deps.pricing.is_free_model(model) {
        None
    } else {
        ctx.deps.pricing.catalog_pricing(provider, model)
    };
    if let Some(value) = catalog {
        return Ok(value);
    }
    Ok(ctx.deps.pricing.resolve_pricing(provider, model))
}

// pricingRepo.js:69-87
fn update_pricing(ctx: &Ctx<'_>, data: &Value) -> Result<Value> {
    if data.is_null() || js::is_undefined(data) {
        return Err(crate::error::Error::named(
            "TypeError",
            "Cannot convert undefined or null to object",
            json!({}),
        ));
    }
    let providers = js::entries(data);
    ctx.adapter.transaction(|db| {
        for (provider, models) in providers {
            let row = db.get(
                "SELECT value FROM kv WHERE scope = 'pricing' AND key = ?",
                &[Value::String(provider.clone())],
            )?;
            if models.is_null() || js::is_undefined(&models) {
                return Err(crate::error::Error::named(
                    "TypeError",
                    "Cannot convert undefined or null to object",
                    json!({}),
                ));
            }
            let parsed = row
                .map(|r| parsed_object(r.get("value").unwrap_or(&Value::Null)))
                .unwrap_or_else(|| json!({}));
            let mut current = js::spread(&json!({}), &parsed);
            for (model, pricing) in js::entries(&models) {
                js::set(&mut current, &model, pricing);
            }
            db.run(
                "INSERT INTO kv(scope, key, value) VALUES('pricing', ?, ?) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value",
                &[Value::String(provider), stringify_json(&current)],
            )?;
        }
        Ok(())
    })?;
    invalidate();
    user_pricing(ctx)
}

// pricingRepo.js:89-111
fn reset_pricing(ctx: &Ctx<'_>, provider: &Value, model: &Value) -> Result<Value> {
    if js::is_undefined(provider) || !js::truthy(provider) {
        return user_pricing(ctx);
    }
    let provider_value = provider.clone();
    ctx.adapter.transaction(|db| {
        if js::is_undefined(model) || !js::truthy(model) {
            db.run(
                "DELETE FROM kv WHERE scope = 'pricing' AND key = ?",
                std::slice::from_ref(&provider_value),
            )?;
            return Ok(());
        }
        let row = db.get(
            "SELECT value FROM kv WHERE scope = 'pricing' AND key = ?",
            std::slice::from_ref(&provider_value),
        )?;
        let mut current = row
            .map(|r| parsed_object(r.get("value").unwrap_or(&Value::Null)))
            .unwrap_or_else(|| json!({}));
        js::delete_strict(&mut current, &js::to_string(model))?;
        if js::keys(&current).is_empty() {
            db.run(
                "DELETE FROM kv WHERE scope = 'pricing' AND key = ?",
                std::slice::from_ref(&provider_value),
            )?;
        } else {
            db.run(
                "INSERT INTO kv(scope, key, value) VALUES('pricing', ?, ?) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value",
                &[provider_value.clone(), stringify_json(&current)],
            )?;
        }
        Ok(())
    })?;
    invalidate();
    user_pricing(ctx)
}

// pricingRepo.js:113-117
fn reset_all_pricing(ctx: &Ctx<'_>) -> Result<Value> {
    kv_clear(&ctx.adapter, "pricing")?;
    invalidate();
    Ok(json!({}))
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let first = arg(args, 0);
    let second = arg(args, 1);
    Some(match name {
        "getPricing" => get_pricing(ctx),
        "getPricingForModel" => get_pricing_for_model(ctx, &first, &second),
        "updatePricing" => update_pricing(ctx, &first),
        "resetPricing" => reset_pricing(ctx, &first, &second),
        "resetAllPricing" => reset_all_pricing(ctx),
        _ => return None,
    })
}
