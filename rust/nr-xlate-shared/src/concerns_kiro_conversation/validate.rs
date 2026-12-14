// file.js:341
use serde_json::{Value, json};

use super::jsh::{ValueSet, get, is_und, length, opt, spread, truthy, und};

/// `xs.map(read)`: the property of every element, or the TypeError of a value without `map`.
fn map_read(values: &Value, name: &str, key: &str) -> Result<Vec<Value>, String> {
    match values {
        Value::Array(items) => items.iter().map(|item| get(item, key)).collect(),
        Value::Null => Err(format!(
            "TypeError: Cannot read properties of null (reading '{key}')"
        )),
        other if is_und(other) => Err(format!(
            "TypeError: Cannot read properties of undefined (reading '{key}')"
        )),
        _ => Err(format!("TypeError: {name}.map is not a function")),
    }
}

/// `list.includes(x)` with SameValueZero.
fn includes(list: &[Value], x: &Value) -> bool {
    list.iter().any(|item| item == x)
}

pub fn validate_kiro_conversation(
    history: Value,
    current: Value,
    specs: Value,
) -> Result<Value, String> {
    let mut errors: Vec<Value> = Vec::new();
    // [...(history || []), currentMessage].filter(Boolean)
    let source = if truthy(&history) { history } else { json!([]) };
    let mut turns = spread("(history || [])", &source)?;
    turns.push(current.clone());
    let turns: Vec<Value> = turns.into_iter().filter(truthy).collect();

    // toolSpecs = [] applies to an undefined argument only (null is not undefined).
    let spec_value = if is_und(&specs) { json!([]) } else { specs };
    let items: Vec<Value> = match &spec_value {
        Value::Array(items) => items.clone(),
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'map')".into());
        }
        _ => return Err("TypeError: toolSpecs.map is not a function".into()),
    };
    let mut spec_names = ValueSet::default();
    for spec in &items {
        // spec?.toolSpecification?.name
        let name = opt(&opt(spec, "toolSpecification"), "name");
        if truthy(&name) {
            spec_names.add(name);
        }
    }
    let mut used_ids = ValueSet::default();

    for index in 0..turns.len() {
        let expected_user = index.is_multiple_of(2);
        // !!turns[index]?.userInputMessage
        let is_user = truthy(&opt(&turns[index], "userInputMessage"));
        if is_user != expected_user {
            errors.push(json!(format!("role:{index}")));
        }
        if !is_user {
            // turns[index].assistantResponseMessage?.toolUses || []
            let message = get(&turns[index], "assistantResponseMessage")?;
            let raw = opt(&message, "toolUses");
            let calls = if truthy(&raw) { raw } else { json!([]) };
            // turns[index + 1]?.userInputMessage?.userInputMessageContext?.toolResults || []
            let next = turns.get(index + 1).cloned().unwrap_or_else(und);
            let next_message = opt(&next, "userInputMessage");
            let context = opt(&next_message, "userInputMessageContext");
            let raw = opt(&context, "toolResults");
            let results = if truthy(&raw) { raw } else { json!([]) };
            let call_ids = map_read(&calls, "calls", "toolUseId")?;
            let result_ids = map_read(&results, "results", "toolUseId")?;
            let pair_differs = length(&calls) != length(&results)
                || call_ids.iter().any(|id| !includes(&result_ids, id));
            if pair_differs {
                errors.push(json!(format!("pair:{index}")));
            }
            for call in spread("calls", &calls)? {
                let id = get(&call, "toolUseId")?;
                if !truthy(&id) || used_ids.has(&id) {
                    errors.push(json!(format!("id:{index}")));
                }
                used_ids.add(id);
                let name = get(&call, "name")?;
                if !spec_names.has(&name) {
                    errors.push(json!(format!("spec:{index}")));
                }
            }
        } else if index == 0 {
            // turns[index].userInputMessage?.userInputMessageContext?.toolResults
            let message = get(&turns[index], "userInputMessage")?;
            let context = opt(&message, "userInputMessageContext");
            let results = opt(&context, "toolResults");
            if truthy(&opt(&results, "length")) {
                errors.push(json!("orphan:0"));
            }
        }
    }
    // currentMessage?.userInputMessage?.content
    let message = opt(&current, "userInputMessage");
    let content = opt(&message, "content");
    if !truthy(&content) {
        errors.push(json!("current"));
    }
    Ok(json!({"valid": errors.is_empty(), "errors": errors}))
}

#[cfg(test)]
mod tests {
    use super::super::jsh::und;
    use super::validate_kiro_conversation;
    use serde_json::json;

    #[test]
    fn alternating_turns_are_valid() {
        let history = json!([
            {"userInputMessage": {"content": "hi"}},
            {"assistantResponseMessage": {"content": "ok"}}
        ]);
        let current = json!({"userInputMessage": {"content": "again"}});
        let out = validate_kiro_conversation(history, current, und()).unwrap();
        assert_eq!(out, json!({"valid": true, "errors": []}));
    }

    #[test]
    fn a_number_turn_records_no_role_error_at_an_odd_index() {
        let out = validate_kiro_conversation(json!(["a", 1]), json!(null), und()).unwrap();
        assert_eq!(out["errors"], json!(["role:0", "current"]));
    }

    #[test]
    fn an_omitted_spec_list_is_empty_but_null_throws() {
        let ok = validate_kiro_conversation(json!([]), json!(null), und()).unwrap();
        assert_eq!(ok["valid"], json!(false));
        let err = validate_kiro_conversation(json!([]), json!(null), json!(null)).unwrap_err();
        assert!(err.starts_with("TypeError: Cannot read properties of null (reading 'map')"));
    }

    #[test]
    fn an_unpaired_tool_call_is_reported() {
        let history = json!([{"userInputMessage": {"content": "x"}}]);
        let current = json!({
            "assistantResponseMessage": {"toolUses": [{"toolUseId": "t1", "name": "read"}]}
        });
        let out = validate_kiro_conversation(history, current, und()).unwrap();
        assert_eq!(out["errors"], json!(["pair:1", "spec:1", "current"]));
    }
}
