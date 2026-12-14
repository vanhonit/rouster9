use serde_json::Value;
use std::collections::BTreeMap;

// file.js:305-328
pub fn build_schema_param_map(requested_tools: &Value) -> BTreeMap<String, Vec<String>> {
    let mut map = BTreeMap::new();
    let Some(tools) = requested_tools.as_array() else {
        return map;
    };
    for tool in tools {
        let Some(function) = tool.get("function") else {
            continue;
        };
        let Some(name) = function.get("name").and_then(Value::as_str) else {
            continue;
        };
        let keys = function
            .get("parameters")
            .and_then(|v| v.get("properties"))
            .filter(|v| v.is_object() && !v.is_array())
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        map.insert(name.to_owned(), keys);
    }
    map
}
