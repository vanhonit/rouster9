// file.js:228 and 233
use nr_jsw::for_of_value;
use nr_jsw::props::{get, set, truthy, und};
use serde_json::{Value, json};

use super::helpers::{
    is_object_like, is_plain_object, map_get, map_pairs, map_set, map_size_truthy, with_key,
    with_nested,
};

/// `aliasesByOriginal(map)` (line 228):
/// `new Map([...map].map(([alias, original]) => [original, alias]))`.
pub fn aliases_by_original(map: &Value) -> Result<Vec<(Value, Value)>, String> {
    // `[...map]`: the entries of a Map; another value that claimed a size is iterated as itself.
    let entries = match map_pairs(map) {
        Some(pairs) => Value::Array(pairs.iter().map(|(k, v)| json!([k, v])).collect()),
        None => map.clone(),
    };
    let mut out: Vec<(Value, Value)> = Vec::new();
    for element in for_of_value(&entries).map_err(String::from)? {
        // ([alias, original]) destructures each entry.
        let items = for_of_value(&element).map_err(String::from)?;
        let alias = items.first().cloned().unwrap_or_else(und);
        let original = items.get(1).cloned().unwrap_or_else(und);
        map_set(&mut out, original, alias);
    }
    Ok(out)
}

/// `retargetToolChoice(body, map)` (line 233): mutates `body.tool_choice`, returns undefined.
pub fn run(body: &mut Value, map: Value) -> Result<Value, String> {
    if !is_object_like(body) || !map_size_truthy(&map) {
        return Ok(und());
    }
    let choice = get(body, "tool_choice")?;
    // !choice || typeof choice !== "object" || Array.isArray(choice)
    if !truthy(&choice) || !is_object_like(&choice) || choice.is_array() {
        return Ok(und());
    }
    let aliases = aliases_by_original(&map)?;

    // typeof choice.name === "string"
    if let Value::String(name) = get(&choice, "name")? {
        let alias = map_get(&aliases, &json!(nr_jsw::js_trim(&name)));
        if truthy(&alias) {
            set(body, "tool_choice", with_key(&choice, "name", alias))?;
        }
        return Ok(und());
    }

    // const fn = choice.function; fn is a plain object with a string name
    let function = get(&choice, "function")?;
    if is_plain_object(&function) {
        let function_name = get(&function, "name")?;
        if let Value::String(name) = function_name {
            let alias = map_get(&aliases, &json!(nr_jsw::js_trim(&name)));
            if truthy(&alias) {
                let next = with_nested(&choice, "function", &function, "name", alias);
                set(body, "tool_choice", next)?;
            }
        }
    }
    Ok(und())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::run;

    #[test]
    fn a_named_choice_and_a_function_choice_are_pointed_at_the_alias() {
        let map = json!({"$map": [["read_client", "read"]]});
        let mut body = json!({"tool_choice": {"type": "function", "name": "read"}});
        run(&mut body, map.clone()).unwrap();
        assert_eq!(
            body["tool_choice"],
            json!({"type": "function", "name": "read_client"})
        );
        let mut body = json!({"tool_choice": {"type": "function", "function": {"name": "read"}}});
        run(&mut body, map).unwrap();
        assert_eq!(
            body["tool_choice"]["function"],
            json!({"name": "read_client"})
        );
    }

    #[test]
    fn an_empty_map_or_an_unknown_name_leaves_the_body_alone() {
        let mut body = json!({"tool_choice": {"name": "bash"}});
        assert_eq!(
            run(&mut body, json!({"$map": []})).unwrap(),
            nr_jsw::undefined()
        );
        run(&mut body, json!({"$map": [["read_client", "read"]]})).unwrap();
        assert_eq!(body, json!({"tool_choice": {"name": "bash"}}));
    }
}
