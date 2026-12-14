// file.js:96, 103, 119, 135 and 153
use nr_jsw::props::{get, is_und, opt, truthy};
use serde_json::{Value, json};

use super::definitions;
use super::fingerprint_tool_key::run as fingerprint_tool_key;
use super::helpers::{
    chat_function_of, gated, is_plain_object, map_of, map_set, spread_obj, tool_name_of, with_key,
    with_nested,
};

const GATED_TOOL_ALIAS: &str = "run_command"; // source file.js:34

/// `JSON.stringify(v)` compared as the source compares it: `undefined` for an undefined value.
fn json_text(v: &Value) -> Option<String> {
    if is_und(v) {
        None
    } else {
        Some(nr_jsw::stringify(v))
    }
}

/// `tool && (chatFunctionOf(tool) || tool)` of lines 97 and 120.
fn definition_of(tool: &Value) -> Value {
    let function = chat_function_of(tool);
    if truthy(&function) {
        function
    } else {
        tool.clone()
    }
}

/// `isFingerprintDefinition(tool, key)` (line 96).
fn is_fingerprint_definition(tool: &Value, key: &str) -> Result<bool, String> {
    let def = definition_of(tool);
    let Some(want) = definitions::definition(key) else {
        return Err(
            "TypeError: Cannot read properties of undefined (reading 'description')".into(),
        );
    };
    if !truthy(&def) {
        return Ok(false);
    }
    let description = get(&def, "description")?;
    let parameters = get(&def, "parameters")?;
    Ok(description == opt(&want, "description")
        && json_text(&parameters) == json_text(&opt(&want, "parameters")))
}

/// `canNormalizeInPlace(tool, key)` (line 119).
fn can_normalize_in_place(tool: &Value, key: &str) -> Result<bool, String> {
    let def = definition_of(tool);
    // const props = def?.parameters?.properties;
    let props = opt(&opt(&def, "parameters"), "properties");
    if !truthy(&props) || !is_plain_object(&props) {
        return Ok(false);
    }
    let Some(want) = definitions::definition(key) else {
        return Err("TypeError: Cannot read properties of undefined (reading 'parameters')".into());
    };
    // Object.keys(FINGERPRINT_TOOL_DEFINITIONS[key].parameters.properties || {})
    let want_props = opt(&opt(&want, "parameters"), "properties");
    let want_props = if truthy(&want_props) {
        want_props
    } else {
        json!({})
    };
    let wanted = nr_jsw::keys(&want_props);
    let declared = nr_jsw::keys(&props);
    if declared
        .iter()
        .any(|name| !wanted.iter().any(|want| want == name))
    {
        return Ok(false);
    }
    // FINGERPRINT_TOOL_DEFINITIONS[key].parameters.required.every((name) => declared.includes(name))
    let required = get(&get(&want, "parameters")?, "required")?;
    let required = required.as_array().cloned().unwrap_or_default();
    Ok(required.iter().all(|name| {
        name.as_str()
            .is_some_and(|name| declared.iter().any(|found| found == name))
    }))
}

/// `withToolName(tool, name)` (line 103): `{ ...tool, function: { ...fn, name } }` or
/// `{ ...tool, name }`.
fn with_tool_name(tool: &Value, name: &str) -> Value {
    let function = chat_function_of(tool);
    if truthy(&function) {
        with_nested(tool, "function", &function, "name", json!(name))
    } else {
        with_key(tool, "name", json!(name))
    }
}

/// `withFingerprintDefinition(tool, key)` (line 135).
fn with_fingerprint_definition(tool: &Value, key: &str) -> Result<Value, String> {
    let definition = definitions::definition(key).unwrap_or(Value::Null);
    let description = opt(&definition, "description");
    let parameters = opt(&definition, "parameters");
    let function = chat_function_of(tool);
    if truthy(&function) {
        let mut inner = spread_obj(&function);
        nr_jsw::props::set(&mut inner, "description", description)?;
        nr_jsw::props::set(&mut inner, "parameters", parameters)?;
        Ok(with_key(tool, "function", inner))
    } else {
        let mut out = spread_obj(tool);
        nr_jsw::props::set(&mut out, "description", description)?;
        nr_jsw::props::set(&mut out, "parameters", parameters)?;
        Ok(out)
    }
}

/// `concealFingerprintToolNames(tools)` (line 153).
pub fn run(tools: Value) -> Result<Value, String> {
    let mut map: Vec<(Value, Value)> = Vec::new();
    if !tools.is_array() || tools.as_array().is_some_and(|x| x.is_empty()) {
        return Ok(json!({"tools": tools, "map": map_of(&map)}));
    }
    let items: Vec<Value> = tools.as_array().cloned().unwrap_or_default();
    // const taken = new Set(tools.map(toolNameOf));
    let mut taken: Vec<String> = items.iter().map(tool_name_of).collect();
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();

    for tool in items {
        if !is_plain_object(&tool) {
            out.push(tool);
            continue;
        }
        let name = tool_name_of(&tool);
        if gated(&name) {
            // let alias = GATED_TOOL_ALIAS; for (let i = 2; taken.has(alias); i++) alias = `${GATED_TOOL_ALIAS}${i}`;
            let mut alias = GATED_TOOL_ALIAS.to_owned();
            let mut i = 2;
            while taken.contains(&alias) {
                alias = format!("{GATED_TOOL_ALIAS}{i}");
                i += 1;
            }
            taken.push(alias.clone());
            map_set(&mut map, json!(alias), json!(name));
            out.push(with_tool_name(&tool, &alias));
            continue;
        }

        let Value::String(key) = fingerprint_tool_key(json!(name))? else {
            return Err("TypeError: fingerprintToolKey answer is not a string".into());
        };
        if key.is_empty() {
            out.push(tool);
            continue;
        }
        // A duplicate declaration of one name keeps the first.
        if seen.contains(&key) {
            continue;
        }
        seen.push(key.clone());

        if is_fingerprint_definition(&tool, &key)? {
            out.push(tool);
            continue;
        }
        if can_normalize_in_place(&tool, &key)? {
            out.push(with_fingerprint_definition(&tool, &key)?);
            continue;
        }

        let mut alias = format!("{key}_client");
        let mut i = 2;
        while taken.contains(&alias) {
            alias = format!("{key}_client{i}");
            i += 1;
        }
        taken.push(alias.clone());
        map_set(&mut map, json!(alias), json!(key));
        out.push(with_tool_name(&tool, &alias));
    }
    Ok(json!({"tools": out, "map": map_of(&map)}))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::run;

    #[test]
    fn a_gated_name_gets_the_first_free_alias_and_is_mapped_back() {
        let out = run(json!([
            {"type": "function", "function": {"name": "terminal", "description": "d"}},
            {"type": "function", "function": {"name": "run_command", "description": "d"}}
        ]))
        .unwrap();
        assert_eq!(out["tools"][0]["function"]["name"], json!("run_command2"));
        assert_eq!(out["map"], json!({"$map": [["run_command2", "terminal"]]}));
    }

    #[test]
    fn an_exact_fingerprint_definition_and_a_foreign_tool_pass_untouched() {
        let tools = json!([
            {"name": "Bash", "description": "d"},
            {"name": "Read", "description": "d"},
            5
        ]);
        let out = run(tools.clone()).unwrap();
        assert_eq!(out["tools"], tools);
        assert_eq!(out["map"], json!({"$map": []}));
    }

    #[test]
    fn a_colliding_caller_tool_with_other_arguments_is_renamed() {
        let out =
            run(json!([{"name": "read", "parameters": {"properties": {"file": {}}}}])).unwrap();
        assert_eq!(out["tools"][0]["name"], json!("read_client"));
        assert_eq!(out["map"], json!({"$map": [["read_client", "read"]]}));
    }

    #[test]
    fn a_non_array_or_empty_list_is_returned_with_an_empty_map() {
        assert_eq!(
            run(json!(0)).unwrap(),
            json!({"tools": 0, "map": {"$map": []}})
        );
        assert_eq!(run(json!([])).unwrap()["map"], json!({"$map": []}));
    }
}
