//! Port of `src/lib/db/repos/nodesRepo.js`.
use super::Ctx;
use crate::{
    error::{Error, Result},
    helpers::{parse_json, stringify_json},
    js,
};
use serde_json::{Value, json};

// nodesRepo.js:5-16
fn row_to_node(row: &Value) -> Value {
    let mut out = parse_json(row.get("data").unwrap_or(&Value::Null), &json!({}));
    for key in ["id", "type", "name", "createdAt", "updatedAt"] {
        js::set(&mut out, key, row.get(key).cloned().unwrap_or(Value::Null));
    }
    out
}
// nodesRepo.js:18-28
fn node_to_row(node: &Value) -> Result<[Value; 6]> {
    let (values, rest) =
        js::destructure("n", node, &["id", "type", "name", "createdAt", "updatedAt"])?;
    Ok([
        values[0].clone(),
        if js::is_undefined(&values[1]) {
            Value::Null
        } else {
            values[1].clone()
        },
        if js::is_undefined(&values[2]) {
            Value::Null
        } else {
            values[2].clone()
        },
        stringify_json(&rest),
        values[3].clone(),
        values[4].clone(),
    ])
}
// nodesRepo.js:30-39
fn upsert(ctx: &Ctx<'_>, node: &Value) -> Result<()> {
    ctx.adapter.run(
        "INSERT INTO providerNodes(id, type, name, data, createdAt, updatedAt)
     VALUES(?, ?, ?, ?, ?, ?)
     ON CONFLICT(id) DO UPDATE SET
       type=excluded.type, name=excluded.name, data=excluded.data, updatedAt=excluded.updatedAt",
        &node_to_row(node)?,
    )?;
    Ok(())
}
// nodesRepo.js:41-48
pub fn get_provider_nodes(ctx: &Ctx<'_>, filter: Option<&Value>) -> Result<Value> {
    if filter.is_some_and(Value::is_null) {
        return Err(Error::named(
            "TypeError",
            "Cannot read properties of null (reading 'type')",
            json!({}),
        ));
    }
    let empty = json!({});
    let filter = filter.unwrap_or(&empty);
    let (sql, params) = if js::truthy(js::get(filter, "type")) {
        (
            "SELECT * FROM providerNodes WHERE type = ?",
            vec![js::get(filter, "type").clone()],
        )
    } else {
        ("SELECT * FROM providerNodes", vec![])
    };
    Ok(Value::Array(
        ctx.adapter
            .all(sql, &params)?
            .iter()
            .map(row_to_node)
            .collect(),
    ))
}
// nodesRepo.js:50-53
pub fn get_provider_node_by_id(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    Ok(ctx
        .adapter
        .get(
            "SELECT * FROM providerNodes WHERE id = ?",
            &[id.cloned().unwrap_or(Value::Null)],
        )?
        .map(|r| row_to_node(&r))
        .unwrap_or(Value::Null))
}
// nodesRepo.js:55-70
pub fn create_provider_node(ctx: &Ctx<'_>, data: Option<&Value>) -> Result<Value> {
    let data = data.unwrap_or(&Value::Null);
    let now = js::iso_string(ctx.clock.new_date());
    let mut node = json!({
        "id": js::get_undefined(data, "id"),
        "type": js::get_undefined(data, "type"),
        "name": js::get_undefined(data, "name"),
        "prefix": js::get_undefined(data, "prefix"),
        "apiType": js::get_undefined(data, "apiType"),
        "baseUrl": js::get_undefined(data, "baseUrl"),
        "createdAt": now,
        "updatedAt": now,
    });
    if !js::truthy(js::get(&node, "id")) {
        js::set(&mut node, "id", Value::String(ctx.deps.uuid.uuid_v4()));
    }
    upsert(ctx, &node)?;
    Ok(node)
}
// nodesRepo.js:72-83
pub fn update_provider_node(
    ctx: &Ctx<'_>,
    id: Option<&Value>,
    data: Option<&Value>,
) -> Result<Value> {
    let mut result = Value::Null;
    ctx.adapter.transaction(|db| {
        if let Some(row) = db.get(
            "SELECT * FROM providerNodes WHERE id = ?",
            &[id.cloned().unwrap_or(Value::Null)],
        )? {
            let mut merged = js::spread(&row_to_node(&row), data.unwrap_or(&Value::Null));
            js::set(
                &mut merged,
                "updatedAt",
                Value::String(js::iso_string(ctx.clock.new_date())),
            );
            upsert(ctx, &merged)?;
            result = merged;
        }
        Ok(())
    })?;
    Ok(result)
}
// nodesRepo.js:85-96
pub fn delete_provider_node(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    let mut removed = Value::Null;
    ctx.adapter.transaction(|db| {
        if let Some(row) = db.get(
            "SELECT * FROM providerNodes WHERE id = ?",
            &[id.cloned().unwrap_or(Value::Null)],
        )? {
            removed = row_to_node(&row);
            db.run(
                "DELETE FROM providerNodes WHERE id = ?",
                &[id.cloned().unwrap_or(Value::Null)],
            )?;
            db.run(
                "DELETE FROM kv WHERE scope = 'customModels' AND key LIKE ?",
                &[Value::String(format!(
                    "{}|%",
                    js::to_string(id.unwrap_or(&Value::Null))
                ))],
            )?;
        }
        Ok(())
    })?;
    Ok(removed)
}
pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let arg = |i: usize| args.get(i).filter(|v| !js::is_undefined(v));
    Some(match name {
        "getProviderNodes" => get_provider_nodes(ctx, arg(0)),
        "getProviderNodeById" => get_provider_node_by_id(ctx, arg(0)),
        "createProviderNode" => create_provider_node(ctx, arg(0)),
        "updateProviderNode" => update_provider_node(ctx, arg(0), arg(1)),
        "deleteProviderNode" => delete_provider_node(ctx, arg(0)),
        _ => return None,
    })
}
