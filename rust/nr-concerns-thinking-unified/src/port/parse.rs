use serde_json::{Value, json};

fn level_budget(value: &str) -> bool {
    matches!(
        value,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}

/// `CODEX_PERSISTENT.level` (registry/codex.js).
pub const PERSISTENT: &str = "persistent";

// file.js:34-46
pub fn parse_suffix(model: Value) -> Result<Value, String> {
    let Some(text) = model.as_str() else {
        return Ok(json!({"cleanModel": model, "override": null}));
    };
    let trimmed = text.trim_end();
    let Some(open) = trimmed.rfind('(') else {
        return Ok(json!({"cleanModel": model, "override": null}));
    };
    if !trimmed.ends_with(')') || trimmed[open + 1..trimmed.len() - 1].contains(['(', ')']) {
        return Ok(json!({"cleanModel": model, "override": null}));
    }
    let clean = trimmed[..open].trim();
    let raw = trimmed[open + 1..trimmed.len() - 1].trim().to_lowercase();
    let override_value = if raw == "none" || raw == "off" {
        json!({"mode": "none"})
    } else if raw == "auto" {
        json!({"mode": "auto"})
    } else if raw == "ultra" || raw == PERSISTENT || level_budget(&raw) {
        json!({"mode": "level", "level": raw})
    } else if raw.chars().all(|c| c.is_ascii_digit()) && !raw.is_empty() {
        let budget = raw.parse::<f64>().map_err(|e| e.to_string())?;
        json!({"mode": "budget", "budget": crate::js::number(budget)})
    } else {
        Value::Null
    };
    Ok(json!({"cleanModel": clean, "override": override_value}))
}
