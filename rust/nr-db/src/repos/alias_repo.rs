//! Port of `src/lib/db/repos/aliasRepo.js`.

use serde_json::{Map, Value, json};

use super::Ctx;
use crate::error::{Error, Result};
use crate::helpers::{kv_get_all, kv_remove, kv_set, parse_json, stringify_json};
use crate::js;

fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or_else(js::undefined)
}

fn object_arg(value: &Value) -> Result<&Value> {
    if value.is_null() || js::is_undefined(value) {
        let (quoted, actual) = if value.is_null() {
            ("object null", "null")
        } else {
            ("undefined", "undefined")
        };
        return Err(Error::named(
            "TypeError",
            format!("Cannot destructure property 'providerAlias' of '{quoted}' as it is {actual}."),
            json!({}),
        ));
    }
    Ok(value)
}

fn prop(object: &Value, key: &str) -> Value {
    object
        .as_object()
        .and_then(|value| value.get(key))
        .cloned()
        .unwrap_or_else(js::undefined)
}

fn js_property_string(value: Value) -> String {
    if js::is_undefined(&value) {
        "undefined".into()
    } else {
        js::to_string(&value)
    }
}

fn truthy_defined(value: &Value) -> bool {
    !js::is_undefined(value) && js::truthy(value)
}

fn custom_key(object: &Value) -> String {
    let provider = object
        .as_object()
        .and_then(|value| value.get("providerAlias"))
        .cloned()
        .unwrap_or_else(js::undefined);
    let id = object
        .as_object()
        .and_then(|value| value.get("id"))
        .cloned()
        .unwrap_or_else(js::undefined);
    let kind = match object
        .as_object()
        .and_then(|value| value.get("type"))
        .cloned()
        .unwrap_or_else(js::undefined)
    {
        value if js::is_undefined(&value) => Value::String("llm".into()),
        value => value,
    };
    format!(
        "{}|{}|{}",
        js_property_string(provider),
        js_property_string(id),
        js_property_string(kind)
    )
}

// aliasRepo.js:10-12
fn get_model_aliases(ctx: &Ctx<'_>) -> Result<Value> {
    kv_get_all(&ctx.adapter, "modelAliases")
}

// aliasRepo.js:14-16
fn set_model_alias(ctx: &Ctx<'_>, alias: &Value, model: &Value) -> Result<Value> {
    ctx.adapter.run(
        "INSERT INTO kv(scope, key, value) VALUES(?, ?, ?) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value",
        &[Value::String("modelAliases".into()), alias.clone(), stringify_json(model)],
    )?;
    Ok(js::undefined())
}

// aliasRepo.js:18-20
fn delete_model_alias(ctx: &Ctx<'_>, alias: &Value) -> Result<Value> {
    ctx.adapter.run(
        "DELETE FROM kv WHERE scope = ? AND key = ?",
        &[Value::String("modelAliases".into()), alias.clone()],
    )?;
    Ok(js::undefined())
}

// aliasRepo.js:27-30
fn get_custom_models(ctx: &Ctx<'_>) -> Result<Value> {
    let all = kv_get_all(&ctx.adapter, "customModels")?;
    Ok(Value::Array(
        js::entries(&all)
            .into_iter()
            .map(|(_, value)| value)
            .collect(),
    ))
}

// aliasRepo.js:34-68
fn add_custom_model(ctx: &Ctx<'_>, input: &Value) -> Result<Value> {
    let object = object_arg(input)?;
    let provider = js::get_undefined(object, "providerAlias");
    let id = js::get_undefined(object, "id");
    let kind = match js::get_undefined(object, "type") {
        value if js::is_undefined(&value) => Value::String("llm".into()),
        value => value,
    };
    let key = custom_key(object);
    let upstream = match object
        .as_object()
        .and_then(|value| value.get("upstreamModelId"))
    {
        Some(Value::String(value)) if !value.trim().is_empty() => {
            Some(Value::String(value.trim().to_string()))
        }
        _ => None,
    };
    let mut added = false;
    ctx.adapter.transaction(|db| {
        let row = db.get(
            "SELECT value FROM kv WHERE scope = 'customModels' AND key = ?",
            &[Value::String(key.clone())],
        )?;
        if let Some(row) = row {
            let mut next = {
                let parsed = parse_json(row.get("value").unwrap_or(&Value::Null), &json!({}));
                if js::truthy(&parsed) {
                    parsed
                } else {
                    json!({})
                }
            };
            let name = prop(object, "name");
            if truthy_defined(&name) {
                js::set(&mut next, "name", name);
            }
            let caps = prop(object, "caps");
            if truthy_defined(&caps) {
                js::set(&mut next, "caps", caps);
            }
            let transport = prop(object, "transport");
            if truthy_defined(&transport) {
                js::set(&mut next, "transport", transport);
            }
            if let Some(value) = upstream.clone() {
                js::set(&mut next, "upstreamModelId", value);
            }
            db.run(
                "UPDATE kv SET value = ? WHERE scope = 'customModels' AND key = ?",
                &[stringify_json(&next), Value::String(key.clone())],
            )?;
        } else {
            let mut next = Map::new();
            next.insert("providerAlias".into(), provider.clone());
            next.insert("id".into(), id.clone());
            next.insert("type".into(), kind.clone());
            let name = prop(object, "name");
            next.insert(
                "name".into(),
                if truthy_defined(&name) {
                    name
                } else {
                    id.clone()
                },
            );
            let caps = prop(object, "caps");
            if truthy_defined(&caps) {
                next.insert("caps".into(), caps);
            }
            let transport = prop(object, "transport");
            if truthy_defined(&transport) {
                next.insert("transport".into(), transport);
            }
            if let Some(value) = upstream {
                next.insert("upstreamModelId".into(), value);
            }
            db.run(
                "INSERT INTO kv(scope, key, value) VALUES('customModels', ?, ?)",
                &[Value::String(key), stringify_json(&Value::Object(next))],
            )?;
            added = true;
        }
        Ok(())
    })?;
    Ok(Value::Bool(added))
}

// aliasRepo.js:70-72
fn delete_custom_model(ctx: &Ctx<'_>, input: &Value) -> Result<Value> {
    let object = object_arg(input)?;
    kv_remove(&ctx.adapter, "customModels", &custom_key(object))?;
    Ok(js::undefined())
}

// aliasRepo.js:75-81
fn get_mitm_alias(ctx: &Ctx<'_>, tool: &Value) -> Result<Value> {
    if !js::is_undefined(tool) && js::truthy(tool) {
        let row = ctx.adapter.get(
            "SELECT value FROM kv WHERE scope = ? AND key = ?",
            &[Value::String("mitmAlias".into()), tool.clone()],
        )?;
        let value = row
            .map(|row| parse_json(row.get("value").unwrap_or(&Value::Null), &Value::Null))
            .unwrap_or(Value::Null);
        Ok(if js::truthy(&value) { value } else { json!({}) })
    } else {
        kv_get_all(&ctx.adapter, "mitmAlias")
    }
}

// aliasRepo.js:83-85
fn set_mitm_alias_all(ctx: &Ctx<'_>, tool: &Value, mappings: &Value) -> Result<Value> {
    let value = if !js::is_undefined(mappings) && js::truthy(mappings) {
        mappings
    } else {
        &json!({})
    };
    kv_set(&ctx.adapter, "mitmAlias", &js::to_string(tool), value)?;
    Ok(js::undefined())
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let first = arg(args, 0);
    let second = arg(args, 1);
    Some(match name {
        "getModelAliases" => get_model_aliases(ctx),
        "setModelAlias" => set_model_alias(ctx, &first, &second),
        "deleteModelAlias" => delete_model_alias(ctx, &first),
        "getCustomModels" => get_custom_models(ctx),
        "addCustomModel" => add_custom_model(ctx, &first),
        "deleteCustomModel" => delete_custom_model(ctx, &first),
        "getMitmAlias" => get_mitm_alias(ctx, &first),
        "setMitmAliasAll" => set_mitm_alias_all(ctx, &first, &second),
        _ => return None,
    })
}
