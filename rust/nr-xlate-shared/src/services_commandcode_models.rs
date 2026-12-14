//! Port of `open-sse/services/commandcodeModels.js`.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

fn undefined() -> Value {
    serde_json::json!({ "$undefined": true })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value
            .as_f64()
            .is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) => true,
        Value::Object(object) => !object.contains_key("$undefined"),
    }
}

fn property(object: &Map<String, Value>, key: &str) -> Value {
    object.get(key).cloned().unwrap_or_else(undefined)
}

fn array_property(object: &Map<String, Value>, key: &str) -> Vec<Value> {
    match object.get(key) {
        Some(Value::Array(values)) => values.clone(),
        _ => Vec::new(),
    }
}

fn nested_property<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Option<&'a Map<String, Value>> {
    object.get(key).and_then(Value::as_object)
}

fn unwrap_object(value: Value) -> Value {
    match value {
        Value::Object(mut object) => {
            if let Some(inner) = object.shift_remove("$object") {
                return unwrap_object(inner);
            }
            Value::Object(
                object
                    .into_iter()
                    .map(|(key, value)| (key, unwrap_object(value)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(unwrap_object).collect()),
        other => other,
    }
}

fn find_data(value: &Value) -> Option<Vec<Value>> {
    match value {
        Value::Object(object) => {
            if let Some(values) = object.get("data").and_then(Value::as_array) {
                return Some(values.clone());
            }
            object.values().find_map(find_data)
        }
        Value::Array(values) => {
            if values.iter().any(|value| {
                value
                    .as_object()
                    .is_some_and(|object| object.contains_key("id"))
            }) {
                return Some(values.clone());
            }
            values.iter().find_map(find_data)
        }
        _ => None,
    }
}

fn model_row(model: &Map<String, Value>) -> Value {
    let id = property(model, "id");
    let display = nested_property(model, "display");
    let label = display
        .map(|value| property(value, "label"))
        .unwrap_or_else(undefined);
    let name = property(model, "name");
    let description = display
        .map(|value| property(value, "description"))
        .unwrap_or_else(undefined);
    let output_name = if truthy(&label) {
        label
    } else if truthy(&name) {
        name
    } else {
        id.clone()
    };
    let output_description = if truthy(&description) {
        description
    } else {
        Value::Null
    };
    let modalities = array_property(model, "inputModalities");
    let efforts = array_property(model, "reasoningEfforts");
    let max_output = match model.get("maxOutputTokens") {
        Some(value) if !value.is_null() => value.clone(),
        _ => undefined(),
    };
    let mut row = Map::new();
    row.insert("id".into(), id);
    row.insert("name".into(), output_name);
    row.insert("description".into(), output_description);
    row.insert("contextLength".into(), property(model, "context_length"));
    row.insert("maxOutputTokens".into(), max_output);
    row.insert(
        "isVL".into(),
        Value::Bool(
            modalities
                .iter()
                .any(|value| value.as_str() == Some("image")),
        ),
    );
    row.insert("isReasoning".into(), Value::Bool(!efforts.is_empty()));
    Value::Object(row)
}

/// Port of `parseCommandCodeModels` (`open-sse/services/commandcodeModels.js:19`).
pub fn parse_command_code_models(data: Value) -> Result<Value, String> {
    let data = unwrap_object(data);
    let models = find_data(&data).unwrap_or_default();
    let rows = models
        .iter()
        .filter_map(Value::as_object)
        .filter(|model| truthy(&property(model, "id")))
        .filter(|model| !truthy(&property(model, "hidden")))
        .map(model_row)
        .collect();
    Ok(Value::Array(rows))
}
