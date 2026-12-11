//! Port of `src/lib/db/repos/apiKeysRepo.js`.
use super::Ctx;
use super::key_access::{key_access_from_columns, key_access_to_columns, key_access_unrestricted};
use crate::error::Result;
use crate::js;
use serde_json::{Value, json};

fn row_to_key(row: Option<&Value>) -> Value {
    let Some(r) = row else {
        return Value::Null;
    };
    json!({
        "id": js::get(r, "id"),
        "key": js::get(r, "key"),
        "name": js::get(r, "name"),
        "machineId": js::get(r, "machineId"),
        "isActive": js::get(r, "isActive") == &json!(1)
            || js::get(r, "isActive") == &json!(true),
        "createdAt": js::get(r, "createdAt"),
        "access": key_access_from_columns(
            js::get(r, "accessRestricted"),
            js::get(r, "accessAllow"),
        ),
    })
}

fn arg(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or_else(js::undefined)
}

// apiKeysRepo.js:19-23
pub fn get_api_keys(ctx: &Ctx<'_>) -> Result<Value> {
    Ok(Value::Array(
        ctx.adapter
            .all("SELECT * FROM apiKeys ORDER BY createdAt ASC", &[])?
            .iter()
            .map(|r| row_to_key(Some(r)))
            .collect(),
    ))
}

// apiKeysRepo.js:25-29
pub fn get_api_key_by_id(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    Ok(row_to_key(
        ctx.adapter
            .get("SELECT * FROM apiKeys WHERE id = ?", &[id])?
            .as_ref(),
    ))
}

// apiKeysRepo.js:32-37
pub fn get_api_key_by_key(ctx: &Ctx<'_>, key: Option<&Value>) -> Result<Value> {
    let key = arg(key);
    if !js::truthy(&key) {
        return Ok(Value::Null);
    }
    Ok(row_to_key(
        ctx.adapter
            .get("SELECT * FROM apiKeys WHERE key = ?", &[key])?
            .as_ref(),
    ))
}

// apiKeysRepo.js:39-59
pub fn create_api_key(
    ctx: &Ctx<'_>,
    name: Option<&Value>,
    machine_id: Option<&Value>,
) -> Result<Value> {
    let name = arg(name);
    let machine = arg(machine_id);
    if !js::truthy(&machine) {
        return Err(crate::error::Error::plain("machineId is required"));
    }
    let generated = ctx
        .deps
        .api_key
        .generate_api_key_with_machine(&js::to_string(&machine))?;
    let now = Value::String(js::iso_string(ctx.clock.new_date()));
    let id = Value::String(ctx.deps.uuid.uuid_v4());
    let key = js::get(&generated, "key").clone();
    let access = key_access_unrestricted();
    let (restricted, allow) = key_access_to_columns(&access);
    let out = json!({
        "id": id,
        "name": name,
        "key": key,
        "machineId": machine,
        "isActive": true,
        "createdAt": now,
        "access": access,
    });
    ctx.adapter.run(
        "INSERT INTO apiKeys(id, key, name, machineId, isActive, createdAt, accessRestricted, accessAllow) VALUES(?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            js::get(&out, "id").clone(),
            js::get(&out, "key").clone(),
            js::get(&out, "name").clone(),
            js::get(&out, "machineId").clone(),
            json!(1),
            js::get(&out, "createdAt").clone(),
            restricted,
            allow,
        ],
    )?;
    Ok(out)
}

// apiKeysRepo.js:61-76
pub fn update_api_key(ctx: &Ctx<'_>, id: Option<&Value>, data: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    let mut result = Value::Null;
    ctx.adapter.transaction(|db| {
        let Some(row) = db.get(
            "SELECT * FROM apiKeys WHERE id = ?",
            std::slice::from_ref(&id),
        )?
        else {
            return Ok(());
        };
        let merged = js::spread(&row_to_key(Some(&row)), data.unwrap_or(&Value::Null));
        let (restricted, allow) = key_access_to_columns(js::get(&merged, "access"));
        let active = if js::truthy(js::get(&merged, "isActive")) {
            1
        } else {
            0
        };
        db.run(
            "UPDATE apiKeys SET key = ?, name = ?, machineId = ?, isActive = ?, accessRestricted = ?, accessAllow = ? WHERE id = ?",
            &[
                js::get(&merged, "key").clone(),
                js::get(&merged, "name").clone(),
                js::get(&merged, "machineId").clone(),
                json!(active),
                restricted,
                allow,
                id.clone(),
            ],
        )?;
        result = row_to_key(
            db.get(
                "SELECT * FROM apiKeys WHERE id = ?",
                std::slice::from_ref(&id),
            )?
            .as_ref(),
        );
        Ok(())
    })?;
    Ok(result)
}

// apiKeysRepo.js:78-82
pub fn delete_api_key(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    Ok(json!(
        ctx.adapter
            .run("DELETE FROM apiKeys WHERE id = ?", &[id])?
            .changes
            > 0
    ))
}

// apiKeysRepo.js:84-89
pub fn validate_api_key(ctx: &Ctx<'_>, key: Option<&Value>) -> Result<Value> {
    let key = arg(key);
    let row = ctx
        .adapter
        .get("SELECT isActive FROM apiKeys WHERE key = ?", &[key])?;
    Ok(json!(row.is_some_and(|r| {
        js::get(&r, "isActive") == &json!(1) || js::get(&r, "isActive") == &json!(true)
    })))
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let missing = js::undefined();
    let arg = |i: usize| {
        args.get(i)
            .filter(|value| !js::is_undefined(value))
            .or(Some(&missing))
    };
    Some(match name {
        "getApiKeys" => get_api_keys(ctx),
        "getApiKeyById" => get_api_key_by_id(ctx, arg(0)),
        "getApiKeyByKey" => get_api_key_by_key(ctx, arg(0)),
        "createApiKey" => create_api_key(ctx, arg(0), arg(1)),
        "updateApiKey" => update_api_key(ctx, arg(0), arg(1)),
        "deleteApiKey" => delete_api_key(ctx, arg(0)),
        "validateApiKey" => validate_api_key(ctx, arg(0)),
        _ => return None,
    })
}
