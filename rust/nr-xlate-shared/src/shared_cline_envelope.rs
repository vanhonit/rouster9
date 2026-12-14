//! Port of `open-sse/shared/clineEnvelope.js`.
#![forbid(unsafe_code)]

mod helpers;

use serde_json::Value;

/// Port of `unwrapClineEnvelope` (`open-sse/shared/clineEnvelope.js:14`).
pub fn unwrap_cline_envelope(body: Value, provider: String) -> Result<Value, String> {
    if !helpers::cline_provider(&provider) {
        return Ok(body);
    }
    let Value::Object(object) = &body else {
        return Ok(body);
    };
    if object.get("success") != Some(&Value::Bool(true)) {
        return Ok(body);
    }
    let Some(Value::Object(data)) = object.get("data") else {
        return Ok(body);
    };
    Ok(Value::Object(data.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unwraps_cline_success() {
        let body = json!({"success": true, "data": {"choices": []}});
        assert_eq!(
            unwrap_cline_envelope(body, "cline".into()),
            Ok(json!({"choices": []}))
        );
    }

    #[test]
    fn leaves_error_envelope() {
        let body = json!({"success": false, "data": {"choices": []}});
        assert_eq!(
            unwrap_cline_envelope(body.clone(), "cline".into()),
            Ok(body)
        );
    }

    #[test]
    fn leaves_other_provider() {
        let body = json!({"success": true, "data": {"choices": []}});
        assert_eq!(
            unwrap_cline_envelope(body.clone(), "openai".into()),
            Ok(body)
        );
    }
}
