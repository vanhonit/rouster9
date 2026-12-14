//! The Rust port of `open-sse/utils/modelMarkers.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `stripModelContextMarker` (`open-sse/utils/modelMarkers.js:14`).
pub fn strip_model_context_marker(
    model_str: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let marker = serde_json::json!({"model": model_str.clone(), "contextMarker": null});
    let Some(raw) = model_str.as_str() else {
        return Ok(marker);
    };
    let trimmed = nr_jsw::js_trim(raw);
    let lower = trimmed.to_ascii_lowercase();
    if !lower.ends_with("[1m]") {
        return Ok(marker);
    }
    let model = &trimmed[..trimmed.len() - 4];
    Ok(serde_json::json!({"model": model, "contextMarker": "1m"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_non_strings() {
        let out = strip_model_context_marker(serde_json::json!(null));
        assert!(out.is_ok());
    }

    #[test]
    fn strips_marker() {
        assert_eq!(
            strip_model_context_marker(serde_json::json!("x[1M]")),
            Ok(serde_json::json!({"model": "x", "contextMarker": "1m"}))
        );
    }

    #[test]
    fn trims_before_matching() {
        assert_eq!(
            strip_model_context_marker(serde_json::json!(" x[1m] ")),
            Ok(serde_json::json!({"model": "x", "contextMarker": "1m"}))
        );
    }
}
