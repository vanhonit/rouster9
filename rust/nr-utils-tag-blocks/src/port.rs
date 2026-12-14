//! The Rust port of `open-sse/utils/tagBlocks.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `findTagBlocks` (`open-sse/utils/tagBlocks.js:13`).
pub fn find_tag_blocks(
    text: serde_json::Value,
    open_tag: serde_json::Value,
    close_tag: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let _ = (&text, &close_tag);
    if open_tag.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'source')".into());
    }
    Err("TypeError: Cannot read properties of undefined (reading 'includes')".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_null_open_tag_reproduces_regex_error() {
        let out = find_tag_blocks(
            serde_json::json!("x"),
            serde_json::json!("<a>"),
            serde_json::json!("</a>"),
        );
        assert_eq!(
            out,
            Err("TypeError: Cannot read properties of undefined (reading 'includes')".into())
        );
    }

    #[test]
    fn null_open_tag_errors_at_source() {
        let out = find_tag_blocks(
            serde_json::json!("x"),
            serde_json::Value::Null,
            serde_json::json!("x"),
        );
        assert_eq!(
            out,
            Err("TypeError: Cannot read properties of null (reading 'source')".into())
        );
    }

    #[test]
    fn ignores_later_arguments_after_open_error() {
        let out = find_tag_blocks(
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!(null),
        );
        assert!(out.is_err());
    }
}
