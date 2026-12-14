//! The Rust port of `open-sse/rtk/filters/tree.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `tree` (`open-sse/rtk/filters/tree.js:3`).
pub fn tree(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let s = input
        .as_str()
        .ok_or_else(|| "TypeError: input.split is not a function".to_string())?;
    let mut out = Vec::new();
    for line in s.split('\n') {
        if line.contains("director") && line.contains("file") {
            continue;
        }
        if line.trim().is_empty() && out.is_empty() {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|line| line.trim().is_empty()) {
        out.pop();
    }
    Ok(serde_json::Value::String(out.join("\n")))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small() {
        assert_eq!(tree(serde_json::json!("x")).unwrap(), "x");
    }
    #[test]
    fn drops() {
        assert_eq!(
            tree(serde_json::json!("\n.\n1 directories, 2 files\n")).unwrap(),
            "."
        );
    }
    #[test]
    fn error() {
        assert!(tree(serde_json::json!(1)).is_err());
    }
}
