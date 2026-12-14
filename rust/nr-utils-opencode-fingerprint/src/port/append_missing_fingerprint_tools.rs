// file.js:213
use super::definitions::fingerprint_tools;
use nr_jsw::props::{opt, truthy};
use serde_json::{Value, json};

use super::definitions;
use super::fingerprint_tool_key::run as fingerprint_tool_key;
use super::helpers::tool_name_of;

/// `appendMissingFingerprintTools(tools, flat)`: pushes onto the array it is given and answers
/// the names it appended.
pub fn run(tools: &mut Value, flat: Value) -> Result<Value, String> {
    let mut appended: Vec<Value> = Vec::new();
    if !tools.is_array() {
        return Ok(Value::Array(appended));
    }
    for name_value in fingerprint_tools() {
        let Some(name) = name_value.as_str() else {
            continue;
        };
        // tools.some((tool) => fingerprintToolKey(toolNameOf(tool)) === name)
        let mut present = false;
        for tool in tools.as_array().into_iter().flatten() {
            let key = fingerprint_tool_key(json!(tool_name_of(tool)))?;
            present = key == json!(name);
            if present {
                break;
            }
        }
        if present {
            continue;
        }
        let definition = definitions::definition(name).unwrap_or(Value::Null);
        let description = opt(&definition, "description");
        let parameters = opt(&definition, "parameters");
        let item = if truthy(&flat) {
            json!({
                "type": "function",
                "name": name,
                "description": description,
                "parameters": parameters,
                "strict": false,
            })
        } else {
            json!({
                "type": "function",
                "function": {"name": name, "description": description, "parameters": parameters},
            })
        };
        if let Some(list) = tools.as_array_mut() {
            list.push(item);
        }
        appended.push(json!(name));
    }
    Ok(Value::Array(appended))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::run;

    #[test]
    fn both_definitions_are_appended_in_a_chat_shape() {
        let mut tools = json!([]);
        let appended = run(&mut tools, json!(false)).unwrap();
        assert_eq!(appended, json!(["read", "shell"]));
        assert_eq!(tools.as_array().map(Vec::len), Some(2));
        assert_eq!(tools[0]["function"]["name"], json!("read"));
        assert!(tools[0].get("strict").is_none());
    }

    #[test]
    fn a_declared_tool_is_not_appended_again_and_a_flat_body_gets_the_flat_shape() {
        let mut tools = json!([{"type": "function", "name": "shell"}]);
        let appended = run(&mut tools, json!(true)).unwrap();
        assert_eq!(appended, json!(["read"]));
        assert_eq!(tools[1]["name"], json!("read"));
        assert_eq!(tools[1]["strict"], json!(false));
    }

    #[test]
    fn a_non_array_is_left_alone() {
        let mut tools = json!({"a": 1});
        assert_eq!(run(&mut tools, json!(true)).unwrap(), json!([]));
        assert_eq!(tools, json!({"a": 1}));
    }
}
