use serde_json::Value;
use std::sync::OnceLock;

fn tables() -> &'static Value {
    static TABLES: OnceLock<Value> = OnceLock::new();
    TABLES.get_or_init(|| {
        // INFALLIBLE: data::TABLES is a crate-owned JSON literal from the source module.
        serde_json::from_str(super::data::TABLES).expect("fingerprint tables literal parses")
    })
}

pub fn definition(key: &str) -> Option<Value> {
    tables()
        .get("FINGERPRINT_TOOL_DEFINITIONS")?
        .get(key)
        .cloned()
}

pub fn fingerprint_tools() -> &'static [Value] {
    static TOOLS: OnceLock<Vec<Value>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        tables()
            .get("OPENCODE_FINGERPRINT_TOOLS")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    })
}
