//! The Rust port of `open-sse/translator/concerns/chunk.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `buildChunk` (`open-sse/translator/concerns/chunk.js:3-11`).
pub fn build_chunk(
    arg0: serde_json::Value,
    delta: serde_json::Value,
    finish_reason: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if arg0.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'id' of 'object null' as it is null.".into(),
        );
    }

    let undefined = crate::js::undefined();
    let property = |name: &str| {
        arg0.as_object()
            .and_then(|object| object.get(name))
            .cloned()
            .unwrap_or_else(|| undefined.clone())
    };
    let finish_reason = if crate::js::is_undefined(&finish_reason) {
        serde_json::Value::Null
    } else {
        finish_reason
    };

    let mut result = serde_json::Map::new();
    result.insert("id".into(), property("id"));
    result.insert(
        "object".into(),
        serde_json::Value::String("chat.completion.chunk".into()),
    );
    result.insert("created".into(), property("created"));
    result.insert("model".into(), property("model"));
    result.insert(
        "choices".into(),
        serde_json::json!([{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason,
        }]),
    );
    Ok(serde_json::Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::build_chunk;

    #[test]
    fn builds_a_chunk() {
        let result = build_chunk(
            serde_json::json!({"id": "req-1", "created": 7, "model": "m"}),
            serde_json::json!({"content": "hi"}),
            serde_json::json!({"$undefined": true}),
        )
        .expect("normal buildChunk call should succeed");
        assert_eq!(result["id"], "req-1");
        assert_eq!(
            result["choices"][0]["finish_reason"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn number_argument_reads_missing_properties_as_undefined() {
        let result = build_chunk(
            serde_json::json!(5),
            serde_json::json!({}),
            serde_json::Value::Null,
        )
        .expect("number destructuring should succeed");
        assert_eq!(result["id"], crate::js::undefined());
        assert_eq!(result["model"], crate::js::undefined());
    }
}
