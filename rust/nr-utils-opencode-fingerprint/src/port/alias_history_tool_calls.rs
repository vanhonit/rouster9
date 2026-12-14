// file.js:256
use nr_jsw::props::{get, opt, set, und};

use super::helpers::is_object_like;
use serde_json::{Value, json};

use super::helpers::{map_get, map_has, map_size_truthy, with_key, with_nested};
use super::retarget_tool_choice::aliases_by_original;

/// `aliasHistoryToolCalls(body, map)` (line 256): renames earlier calls in `body.input` and
/// `body.messages`, returns undefined.
pub fn run(body: &mut Value, map: Value) -> Result<Value, String> {
    if !is_object_like(body) || !map_size_truthy(&map) {
        return Ok(und());
    }
    let aliases = aliases_by_original(&map)?;

    // if (Array.isArray(body.input)) body.input = body.input.map(...)
    if get(body, "input")?.is_array() {
        let input = get(body, "input")?;
        let items = input.as_array().cloned().unwrap_or_default();
        let mut renamed: Vec<Value> = Vec::new();
        for item in &items {
            // item?.type === "function_call" && aliases.has(item.name)
            let is_call = opt(item, "type") == json!("function_call");
            let renamed_item = if is_call && map_has(&aliases, &get(item, "name")?) {
                with_key(item, "name", map_get(&aliases, &get(item, "name")?))
            } else {
                item.clone()
            };
            renamed.push(renamed_item);
        }
        set(body, "input", Value::Array(renamed))?;
    }

    // if (Array.isArray(body.messages)) body.messages = body.messages.map((msg) => ...)
    if get(body, "messages")?.is_array() {
        let messages = get(body, "messages")?;
        let items = messages.as_array().cloned().unwrap_or_default();
        let mut renamed: Vec<Value> = Vec::new();
        for msg in &items {
            // if (!Array.isArray(msg?.tool_calls)) return msg;
            if !opt(msg, "tool_calls").is_array() {
                renamed.push(msg.clone());
                continue;
            }
            let calls = get(msg, "tool_calls")?;
            let calls = calls.as_array().cloned().unwrap_or_default();
            let mut next_calls: Vec<Value> = Vec::new();
            for call in &calls {
                // aliases.has(call?.function?.name)
                let name = opt(&opt(call, "function"), "name");
                if !map_has(&aliases, &name) {
                    next_calls.push(call.clone());
                    continue;
                }
                // { ...call, function: { ...call.function, name: aliases.get(call.function.name) } }
                let function = get(call, "function")?;
                let function_name = get(&function, "name")?;
                let alias = map_get(&aliases, &function_name);
                next_calls.push(with_nested(call, "function", &function, "name", alias));
            }
            renamed.push(with_key(msg, "tool_calls", Value::Array(next_calls)));
        }
        set(body, "messages", Value::Array(renamed))?;
    }
    Ok(und())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::run;

    #[test]
    fn earlier_calls_are_renamed_in_both_shapes() {
        let map = json!({"$map": [["read_client", "read"]]});
        let mut body = json!({
            "input": [
                {"type": "function_call", "name": "read"},
                {"type": "message", "name": "read"}
            ],
            "messages": [
                {"role": "assistant", "tool_calls": [{"id": "c1", "function": {"name": "read"}}]},
                {"role": "user"}
            ]
        });
        run(&mut body, map).unwrap();
        assert_eq!(body["input"][0]["name"], json!("read_client"));
        assert_eq!(body["input"][1]["name"], json!("read"));
        assert_eq!(
            body["messages"][0]["tool_calls"][0]["function"]["name"],
            json!("read_client")
        );
        assert_eq!(body["messages"][1], json!({"role": "user"}));
    }

    #[test]
    fn an_empty_map_changes_nothing() {
        let mut body = json!({"input": [{"type": "function_call", "name": "read"}]});
        run(&mut body, json!({"$map": []})).unwrap();
        assert_eq!(body["input"][0]["name"], json!("read"));
    }

    #[test]
    fn a_null_call_or_item_is_passed_through() {
        let map = json!({"$map": [["read_client", "read"]]});
        let mut body = json!({"messages": [{"tool_calls": [null]}], "input": [null]});
        run(&mut body, map).unwrap();
        assert_eq!(body["messages"][0]["tool_calls"][0], json!(null));
        assert_eq!(body["input"][0], json!(null));
    }
}
