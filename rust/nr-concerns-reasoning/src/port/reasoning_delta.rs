use serde_json::{Map, Value};

// file.js:8-12
pub fn run(text: Value, with_role: Value) -> Result<Value, String> {
    let mut out = Map::new();
    if with_role.as_bool() == Some(true) {
        out.insert(
            "role".to_owned(),
            Value::String(nr_xlate_consts::ROLE::ASSISTANT.to_owned()),
        );
    }
    out.insert("reasoning_content".to_owned(), text);
    Ok(Value::Object(out))
}
