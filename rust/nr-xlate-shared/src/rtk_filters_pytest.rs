//! The Rust port of `open-sse/rtk/filters/pytest.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `pytest` (`open-sse/rtk/filters/pytest.js:7`).
pub fn pytest(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let text = input.as_str().ok_or_else(|| {
        if input.is_null() {
            "TypeError: Cannot read properties of null (reading 'includes')".to_string()
        } else {
            "TypeError: input.includes is not a function".to_string()
        }
    })?;
    let text = if text.contains('\u{1b}') {
        strip_ansi(text)
    } else {
        text.to_string()
    };
    let lines: Vec<&str> = text.split('\n').collect();
    let start = lines.iter().position(|line| {
        let trimmed = line.trim();
        (trimmed.starts_with("=") && trimmed.ends_with("=") && trimmed.contains("FAILURES"))
            || (trimmed.starts_with("=") && trimmed.ends_with("=") && trimmed.contains("ERRORS"))
    });
    let Some(start) = start else {
        return Ok(serde_json::Value::String(text));
    };
    let mut out = lines[start..].join("\n");
    while out.ends_with('\n') {
        out.pop();
    }
    Ok(serde_json::Value::String(out))
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::pytest;
    #[test]
    fn keeps_plain() {
        assert_eq!(pytest(serde_json::json!("x")).unwrap(), "x");
    }
    #[test]
    fn strips_header() {
        assert_eq!(
            pytest(serde_json::json!("a\n=== FAILURES ===\nb")).unwrap(),
            "=== FAILURES ===\nb"
        );
    }
    #[test]
    fn strips_ansi() {
        assert_eq!(
            pytest(serde_json::json!("=== ERRORS ===\n\u{1b}[31mE\u{1b}[0m")).unwrap(),
            "=== ERRORS ===\nE"
        );
    }
}
