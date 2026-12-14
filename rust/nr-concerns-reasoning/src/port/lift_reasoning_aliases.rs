use serde_json::Value;

// file.js:21-26
pub fn run(delta: Value) -> Result<Value, String> {
    if !nr_jsw::is_object(&delta) {
        return Ok(delta);
    }
    if delta
        .get("reasoning_content")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.is_empty())
    {
        return Ok(delta);
    }
    let text = super::extract_reasoning_text::run(delta.clone())?;
    if !text.as_str().is_some_and(|value| !value.is_empty()) {
        return Ok(delta);
    }
    let mut result = match delta {
        Value::Object(object) => object,
        _ => return Ok(delta),
    };
    result.insert("reasoning_content".to_owned(), text);
    Ok(Value::Object(result))
}
