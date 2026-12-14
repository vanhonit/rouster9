//! The Rust port of `open-sse/translator/concerns/image.js`.

#![forbid(unsafe_code)]

/// Port of `encodeDataUri` (`open-sse/translator/concerns/image.js:2`).
pub fn encode_data_uri(
    mime_type: serde_json::Value,
    base64: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let mime_type = if nr_jsw::is_undefined(&mime_type) {
        "undefined".to_string()
    } else {
        nr_jsw::js_to_string(&mime_type)
    };
    let base64 = if nr_jsw::is_undefined(&base64) {
        "undefined".to_string()
    } else {
        nr_jsw::js_to_string(&base64)
    };
    Ok(serde_json::Value::String(format!(
        "data:{mime_type};base64,{base64}"
    )))
}

/// Port of `parseDataUri` (`open-sse/translator/concerns/image.js:9`).
pub fn parse_data_uri(url: serde_json::Value) -> Result<serde_json::Value, String> {
    let Some(url) = url.as_str() else {
        return Ok(serde_json::Value::Null);
    };
    let Some(rest) = url.strip_prefix("data:") else {
        return Ok(serde_json::Value::Null);
    };
    let Some(separator) = rest.find(";base64,") else {
        return Ok(serde_json::Value::Null);
    };
    let mime_type = &rest[..separator];
    let base64 = &rest[separator + ";base64,".len()..];
    if mime_type.is_empty() || mime_type.contains(';') || base64.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    Ok(serde_json::json!({
        "mimeType": mime_type,
        "base64": base64,
    }))
}

#[cfg(test)]
mod tests {
    use super::{encode_data_uri, parse_data_uri};
    use serde_json::json;

    #[test]
    fn encode_string_values() {
        assert_eq!(
            encode_data_uri(json!("image/png"), json!("abc")).unwrap(),
            json!("data:image/png;base64,abc")
        );
    }

    #[test]
    fn encode_js_coercions() {
        assert_eq!(
            encode_data_uri(json!([]), json!({"x": 1})).unwrap(),
            json!("data:;base64,[object Object]")
        );
    }

    #[test]
    fn encode_undefined_marker() {
        assert_eq!(
            encode_data_uri(nr_jsw::undefined(), nr_jsw::undefined()).unwrap(),
            json!("data:undefined;base64,undefined")
        );
    }

    #[test]
    fn parse_png_uri() {
        assert_eq!(
            parse_data_uri(json!("data:image/png;base64,abc")).unwrap(),
            json!({"mimeType": "image/png", "base64": "abc"})
        );
    }

    #[test]
    fn parse_payload_with_newlines() {
        assert_eq!(
            parse_data_uri(json!("data:text/plain;base64,a\n b")).unwrap(),
            json!({"mimeType": "text/plain", "base64": "a\n b"})
        );
    }

    #[test]
    fn parse_rejects_empty_or_invalid_inputs() {
        assert_eq!(
            parse_data_uri(json!("data:image/png;base64,")).unwrap(),
            json!(null)
        );
        assert_eq!(
            parse_data_uri(json!("data:image/png,abc")).unwrap(),
            json!(null)
        );
        assert_eq!(parse_data_uri(json!(42)).unwrap(), json!(null));
    }
}
