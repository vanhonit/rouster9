//! The Rust port of `open-sse/translator/concerns/thinking.js`.

#![forbid(unsafe_code)]

mod constants {
    // Source: open-sse/translator/concerns/thinking.js (shared constants move later).
    #[expect(
        dead_code,
        reason = "shared constant retained for the constants crate move"
    )]
    pub const EFFORT_LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];
    // Source: open-sse/translator/concerns/thinking.js (shared constants move later).
    pub const LEVEL_TO_BUDGET: [(&str, f64); 7] = [
        ("none", 0.0),
        ("minimal", 512.0),
        ("low", 1024.0),
        ("medium", 8192.0),
        // recorded-literal: source table value from thinking.js
        ("high", 24576.0),
        // recorded-literal: source table value from thinking.js
        ("xhigh", 32768.0),
        ("max", 128000.0),
    ];
}

fn undefined() -> serde_json::Value {
    crate::js::undefined()
}

// file.js:21-24
pub fn effort_to_budget(effort: serde_json::Value) -> Result<serde_json::Value, String> {
    if !nr_jsw::truthy(&effort) {
        return Ok(undefined());
    }
    let key = nr_jsw::to_lower(&nr_jsw::js_to_string(&effort));
    if let Some((_, budget)) = constants::LEVEL_TO_BUDGET
        .iter()
        .find(|(name, _)| *name == key)
    {
        return Ok(nr_jsw::number(*budget));
    }
    // A plain object lookup sees Object.prototype. Its function-valued members stringify as
    // undefined; __proto__ is the one relevant object-valued member.
    if key == "__proto__" {
        return Ok(serde_json::json!({}));
    }
    let prototype_member = matches!(
        key.as_str(),
        "constructor"
            | "toString"
            | "toLocaleString"
            | "valueOf"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "__defineGetter__"
            | "__defineSetter__"
            | "__lookupGetter__"
            | "__lookupSetter__"
    );
    if prototype_member {
        return Ok(undefined());
    }
    Ok(undefined())
}

// file.js:31-36
pub fn effort_to_thinking_level(effort: serde_json::Value) -> Result<serde_json::Value, String> {
    let level = nr_jsw::js_trim(&nr_jsw::to_lower(&nr_jsw::js_to_string(&effort)));
    let result = if level == "none" || level == "off" {
        "minimal"
    } else if level == "max" {
        "high"
    } else {
        level.as_str()
    };
    Ok(serde_json::Value::String(result.to_string()))
}

// file.js:42-51
pub fn budget_to_level(budget: serde_json::Value) -> Result<serde_json::Value, String> {
    let value = nr_jsw::to_number(&budget);
    if !value.is_finite() || value <= 0.0 {
        return Ok(serde_json::Value::Null);
    }
    let level = if value <= 768.0 {
        "minimal"
    } else if value <= 4096.0 {
        "low"
    } else if value <= 16384.0 {
        "medium"
    } else if value <= 28672.0 {
        "high"
    } else if value <= (32768.0 + 128000.0) / 2.0 {
        "xhigh"
    } else {
        "max"
    };
    Ok(serde_json::Value::String(level.to_string()))
}

// file.js:54-59
pub fn budget_to_effort(budget: serde_json::Value) -> Result<serde_json::Value, String> {
    if !nr_jsw::truthy(&budget) {
        return Ok(serde_json::Value::Null);
    }
    let value = nr_jsw::to_number(&budget);
    let effort = if value <= 0.0 {
        return Ok(serde_json::Value::Null);
    } else if value <= 2048.0 {
        "low"
    } else if value <= 16384.0 {
        "medium"
    } else {
        "high"
    };
    Ok(serde_json::Value::String(effort.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_budget_maps_and_prototype_members_are_undefined() {
        assert_eq!(
            effort_to_budget(serde_json::json!("LOW")).unwrap(),
            serde_json::json!(1024)
        );
        assert_eq!(
            effort_to_budget(serde_json::json!("constructor")).unwrap(),
            undefined()
        );
        assert_eq!(
            effort_to_budget(serde_json::json!("toString")).unwrap(),
            undefined()
        );
    }

    #[test]
    fn effort_level_normalizes() {
        assert_eq!(
            effort_to_thinking_level(serde_json::json!("  OFF ")).unwrap(),
            serde_json::json!("minimal")
        );
    }

    #[test]
    fn budget_level_coerces_number() {
        assert_eq!(
            budget_to_level(serde_json::json!("4096")).unwrap(),
            serde_json::json!("low")
        );
        assert_eq!(
            budget_to_level(serde_json::json!(0)).unwrap(),
            serde_json::Value::Null
        );
    }

    #[test]
    fn budget_effort_uses_truthiness_then_comparison() {
        assert_eq!(
            budget_to_effort(serde_json::json!(2048)).unwrap(),
            serde_json::json!("low")
        );
        assert_eq!(
            budget_to_effort(serde_json::json!(false)).unwrap(),
            serde_json::Value::Null
        );
    }
}
