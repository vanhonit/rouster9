//! Port of `src/lib/db/repos/disabledModelsRepo.js`.

use super::Ctx;
use crate::error::Result;
use crate::helpers::{parse_json, stringify_json};
use crate::js;
use serde_json::{Map, Value, json};

const SCOPE: &str = "disabledModels";

fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or_else(js::undefined)
}

fn parsed_value(value: &Value) -> Value {
    parse_json(value, &json!([]))
}

fn parsed_array(value: &Value) -> Value {
    let parsed = parsed_value(value);
    if js::truthy(&parsed) {
        parsed
    } else {
        json!([])
    }
}

// disabledModelsRepo.js:6-12
fn get_disabled_models(ctx: &Ctx<'_>) -> Result<Value> {
    let rows = ctx.adapter.all(
        "SELECT key, value FROM kv WHERE scope = ?",
        &[Value::String(SCOPE.into())],
    )?;
    let mut output = Map::new();
    for row in rows {
        let key = js::to_string(row.get("key").unwrap_or(&Value::Null));
        output.insert(key, parsed_value(row.get("value").unwrap_or(&Value::Null)));
    }
    Ok(Value::Object(output))
}

// disabledModelsRepo.js:14-18
fn get_disabled_by_provider(ctx: &Ctx<'_>, provider: &Value) -> Result<Value> {
    let row = ctx.adapter.get(
        "SELECT value FROM kv WHERE scope = ? AND key = ?",
        &[Value::String(SCOPE.into()), provider.clone()],
    )?;
    Ok(row
        .map(|r| parsed_array(r.get("value").unwrap_or(&Value::Null)))
        .unwrap_or_else(|| json!([])))
}

// disabledModelsRepo.js:21-33
fn disable_models(ctx: &Ctx<'_>, provider: &Value, ids: &Value) -> Result<Value> {
    if js::is_undefined(provider) || !js::truthy(provider) || !js::is_array(ids) {
        return Ok(js::undefined());
    }
    ctx.adapter.transaction(|db| {
        let row = db.get(
            "SELECT value FROM kv WHERE scope = ? AND key = ?",
            &[Value::String(SCOPE.into()), provider.clone()],
        )?;
        let current = row.map(|r| parsed_array(r.get("value").unwrap_or(&Value::Null))).unwrap_or_else(|| json!([]));
        let current_array = current.as_array().ok_or_else(|| {
            crate::error::Error::named("TypeError", "current is not iterable", json!({}))
        })?;
        let mut merged = current_array.to_vec();
        for id in ids.as_array().map_or(&[][..], |values| values) {
            if !merged.contains(id) {
                merged.push(id.clone());
            }
        }
        db.run(
            "INSERT INTO kv(scope, key, value) VALUES(?, ?, ?) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value",
            &[
                Value::String(SCOPE.into()),
                provider.clone(),
                stringify_json(&Value::Array(merged)),
            ],
        )?;
        Ok(())
    })?;
    Ok(js::undefined())
}

// disabledModelsRepo.js:35-56
fn enable_models(ctx: &Ctx<'_>, provider: &Value, ids: &Value) -> Result<Value> {
    if js::is_undefined(provider) || !js::truthy(provider) {
        return Ok(js::undefined());
    }
    ctx.adapter.transaction(|db| {
        if !js::is_array(ids) || ids.as_array().is_some_and(Vec::is_empty) {
            db.run("DELETE FROM kv WHERE scope = ? AND key = ?", &[Value::String(SCOPE.into()), provider.clone()])?;
            return Ok(())
        }
        let row = db.get(
            "SELECT value FROM kv WHERE scope = ? AND key = ?",
            &[Value::String(SCOPE.into()), provider.clone()],
        )?;
        let current = row.map(|r| parsed_array(r.get("value").unwrap_or(&Value::Null))).unwrap_or_else(|| json!([]));
        let current_array = current.as_array().ok_or_else(|| {
            crate::error::Error::named("TypeError", "current.filter is not a function", json!({}))
        })?;
        let ids_array = ids.as_array().map_or(&[][..], |values| values);
        let next: Vec<Value> = current_array
            .iter()
            .filter(|id| !ids_array.contains(id))
            .cloned()
            .collect();
        if next.is_empty() {
            db.run(
                "DELETE FROM kv WHERE scope = ? AND key = ?",
                &[Value::String(SCOPE.into()), provider.clone()],
            )?;
        } else {
            db.run(
                "INSERT INTO kv(scope, key, value) VALUES(?, ?, ?) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value",
                &[
                    Value::String(SCOPE.into()),
                    provider.clone(),
                    stringify_json(&Value::Array(next)),
                ],
            )?;
        }
        Ok(())
    })?;
    Ok(js::undefined())
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let first = arg(args, 0);
    let second = arg(args, 1);
    Some(match name {
        "getDisabledModels" => get_disabled_models(ctx),
        "getDisabledByProvider" => get_disabled_by_provider(ctx, &first),
        "disableModels" => disable_models(ctx, &first, &second),
        "enableModels" => enable_models(ctx, &first, &second),
        _ => return None,
    })
}
