use nr_jsw::stringify;
use nr_xlate_shared::translator_web_tools::get_tool_nonce;
use serde_json::{Value, json};

// file.js:60-115
pub fn run(tools: Value) -> Result<Value, String> {
    if !matches!(tools, Value::Array(ref a) if !a.is_empty()) {
        return Ok(json!(""));
    }
    let nonce = get_tool_nonce(tools.clone())?;
    let Some(nonce) = nonce.as_str() else {
        return Ok(json!(""));
    };
    if nonce.is_empty() {
        return Ok(json!(""));
    }
    let mut lines = Vec::new();
    for tool in tools.as_array().into_iter().flatten() {
        let Some(function) = tool.get("function") else {
            continue;
        };
        let Some(name) = function.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let description = function
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let parameters = function.get("parameters");
        let params = if let Some(mut schema) = parameters.and_then(Value::as_object).cloned() {
            let properties = schema
                .get("properties")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut properties = properties;
            properties.insert("_nonce".into(), json!({"type":"string","const":nonce}));
            schema.insert("properties".into(), Value::Object(properties));
            let mut required = schema
                .get("required")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !required.iter().any(|v| v == "_nonce") {
                required.push("_nonce".into());
            }
            schema.insert("required".into(), json!(required));
            stringify(&Value::Object(schema))
        } else {
            parameters.map(stringify).unwrap_or_default()
        };
        lines.push(format!(
            "- {name}{desc}{params}",
            desc = if description.is_empty() {
                String::new()
            } else {
                format!(": {description}")
            },
            params = if params.is_empty() {
                String::new()
            } else {
                format!("\n  parameters: {params}")
            }
        ));
    }
    if lines.is_empty() {
        return Ok(json!(""));
    }
    let mut output = vec![
        "You can call tools. To call a tool, output ONLY this exact block (no markdown fence):".to_owned(),
        format!("<tool>{{\"name\": \"<tool_name>\", \"arguments\": {{ ... }}, \"_nonce\": \"{nonce}\"}}</tool>"),
        "Rules:".into(),
        "- Use exactly <tool>...</tool>. Do NOT use <tool:name>, <tool_call>, <name>, <parameter>, id=/name= attributes, <｜｜DSML｜｜> markers, or code fences.".into(),
        format!("- Include the secret binding \"_nonce\": \"{nonce}\" exactly as shown."),
        "- \"name\" must be one of the tools below; \"arguments\" must be a JSON object.".into(),
        "- When a tool is needed, emit the <tool> block instead of only describing the plan.".into(),
        "- Emit one <tool> block per call; you may put several blocks back to back.".into(),
        "- If your runtime forces DSML instead, every DSML invoke MUST include this exact binding:".into(),
        format!("<｜｜DSML｜｜ parameter name=\"_nonce\" string=\"true\">{nonce}</｜｜DSML｜｜ parameter>"),
        "  A DSML invoke without that binding is invalid and will be rejected.".into(),
        "- If no tool is needed, just answer normally without any <tool> block.".into(),
        String::new(), "Available tools:".into(),
    ];
    output.extend(lines);
    Ok(json!(output.join("\n")))
}
