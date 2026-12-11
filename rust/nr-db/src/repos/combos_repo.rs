//! Port of `src/lib/db/repos/combosRepo.js`.

use serde_json::{Value, json};

use super::Ctx;
use crate::error::Result;
use crate::helpers::{parse_json, stringify_json};
use crate::js;

fn row_to_combo(row: Option<&Value>) -> Value {
    let Some(row) = row else { return Value::Null };
    json!({
        "id": js::get(row, "id"),
        "name": js::get(row, "name"),
        "kind": js::get(row, "kind"),
        "models": parse_json(js::get(row, "models"), &json!([])),
        "createdAt": js::get(row, "createdAt"),
        "updatedAt": js::get(row, "updatedAt"),
    })
}

fn arg(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or_else(js::undefined)
}

// combosRepo.js:17-21
pub fn get_combos(ctx: &Ctx<'_>) -> Result<Value> {
    Ok(Value::Array(
        ctx.adapter
            .all("SELECT * FROM combos ORDER BY createdAt ASC", &[])?
            .iter()
            .map(|row| row_to_combo(Some(row)))
            .collect(),
    ))
}
// combosRepo.js:23-27
pub fn get_combo_by_id(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    Ok(row_to_combo(
        ctx.adapter
            .get("SELECT * FROM combos WHERE id = ?", &[arg(id)])?
            .as_ref(),
    ))
}
// combosRepo.js:29-33
pub fn get_combo_by_name(ctx: &Ctx<'_>, name: Option<&Value>) -> Result<Value> {
    Ok(row_to_combo(
        ctx.adapter
            .get("SELECT * FROM combos WHERE name = ?", &[arg(name)])?
            .as_ref(),
    ))
}
// combosRepo.js:35-51
pub fn create_combo(ctx: &Ctx<'_>, data: Option<&Value>) -> Result<Value> {
    let data = data.unwrap_or(&Value::Null);
    let now = Value::String(js::iso_string(ctx.clock.new_date()));
    let models = if js::truthy(js::get(data, "models")) {
        js::get(data, "models").clone()
    } else {
        json!([])
    };
    let kind = if js::truthy(js::get(data, "kind")) {
        js::get(data, "kind").clone()
    } else {
        Value::Null
    };
    let combo = json!({
        "id": ctx.deps.uuid.uuid_v4(),
        "name": js::get(data, "name"),
        "kind": kind.clone(),
        "models": models.clone(),
        "createdAt": now,
        "updatedAt": now,
    });
    ctx.adapter.run(
        "INSERT INTO combos(id, name, kind, models, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)",
        &[
            js::get(&combo, "id").clone(),
            js::get(&combo, "name").clone(),
            js::get(&combo, "kind").clone(),
            stringify_json(js::get(&combo, "models")),
            now.clone(),
            now,
        ],
    )?;
    Ok(combo)
}
// combosRepo.js:53-67
pub fn update_combo(ctx: &Ctx<'_>, id: Option<&Value>, data: Option<&Value>) -> Result<Value> {
    let id = arg(id);
    let mut result = Value::Null;
    ctx.adapter.transaction(|db| {
        let Some(row) = db.get(
            "SELECT * FROM combos WHERE id = ?",
            std::slice::from_ref(&id),
        )?
        else {
            return Ok(());
        };
        let mut merged = js::spread(&row_to_combo(Some(&row)), data.unwrap_or(&Value::Null));
        js::set(
            &mut merged,
            "updatedAt",
            Value::String(js::iso_string(ctx.clock.new_date())),
        );
        let default_models = json!([]);
        let models = if js::truthy(js::get(&merged, "models")) {
            js::get(&merged, "models")
        } else {
            &default_models
        };
        db.run(
            "UPDATE combos SET name = ?, kind = ?, models = ?, updatedAt = ? WHERE id = ?",
            &[
                js::get(&merged, "name").clone(),
                js::get(&merged, "kind").clone(),
                stringify_json(models),
                js::get(&merged, "updatedAt").clone(),
                id,
            ],
        )?;
        result = merged;
        Ok(())
    })?;
    Ok(result)
}
// combosRepo.js:69-73
pub fn delete_combo(ctx: &Ctx<'_>, id: Option<&Value>) -> Result<Value> {
    Ok(json!(
        ctx.adapter
            .run("DELETE FROM combos WHERE id = ?", &[arg(id)])?
            .changes
            > 0
    ))
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let missing = js::undefined();
    let arg = |i: usize| {
        args.get(i)
            .filter(|value| !js::is_undefined(value))
            .or(Some(&missing))
    };
    Some(match name {
        "getCombos" => get_combos(ctx),
        "getComboById" => get_combo_by_id(ctx, arg(0)),
        "getComboByName" => get_combo_by_name(ctx, arg(0)),
        "createCombo" => create_combo(ctx, arg(0)),
        "updateCombo" => update_combo(ctx, arg(0), arg(1)),
        "deleteCombo" => delete_combo(ctx, arg(0)),
        _ => return None,
    })
}
