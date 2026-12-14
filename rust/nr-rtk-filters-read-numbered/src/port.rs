//! The Rust port of `open-sse/rtk/filters/readNumbered.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

mod constants {
    pub const HEAD: usize = 120;
    pub const TAIL: usize = 60;
    pub const MIN: usize = 250;
}
/// Port of `readNumbered` (`open-sse/rtk/filters/readNumbered.js:7`).
pub fn read_numbered(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let s = input
        .as_str()
        .ok_or_else(|| "TypeError: input.split is not a function".to_string())?;
    let lines: Vec<&str> = s.split('\n').collect();
    if lines.len() < constants::MIN {
        return Ok(input);
    }
    let cut = lines.len() - constants::HEAD - constants::TAIL;
    let mut out = lines[..constants::HEAD].join("\n");
    out.push_str(&format!("\n... +{cut} lines truncated (file continues)\n"));
    out.push_str(&lines[lines.len() - constants::TAIL..].join("\n"));
    Ok(serde_json::Value::String(out))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small() {
        assert_eq!(read_numbered(serde_json::json!("x")).unwrap(), "x");
    }
    #[test]
    fn error() {
        assert!(read_numbered(serde_json::json!(1)).is_err());
    }
    #[test]
    fn count() {
        let s = (0..260)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            read_numbered(serde_json::json!(s))
                .unwrap()
                .as_str()
                .unwrap()
                .contains("truncated")
        );
    }
}
