//! The Rust port of `open-sse/rtk/filters/searchList.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

mod constants {
    pub const PER_DIR: usize = 10;
    pub const TOTAL_DIR: usize = 20;
}
/// Port of `searchList` (`open-sse/rtk/filters/searchList.js:7`).
pub fn search_list(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let s = input
        .as_str()
        .ok_or_else(|| "TypeError: input.split is not a function".to_string())?;
    let mut lines = s.split('\n');
    let header = lines.next().unwrap_or("");
    let mut groups: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for raw in lines {
        let t = raw.trim();
        if let Some(path) = t.strip_prefix("- ") {
            let (dir, name) = match path.rfind('/') {
                Some(i) => (if i == 0 { "/" } else { &path[..i] }, &path[i + 1..]),
                None => (".", path),
            };
            groups
                .entry(dir.to_string())
                .or_default()
                .push(name.to_string());
        }
    }
    let total: usize = groups.values().map(Vec::len).sum();
    if total == 0 {
        return Ok(serde_json::Value::String(s.to_string()));
    }
    let mut out = format!("{header}\n{total} files in {} dirs:\n\n", groups.len());
    for (i, (dir, names)) in groups.iter().enumerate() {
        if i >= constants::TOTAL_DIR {
            break;
        }
        out.push_str(&format!("{dir}/ ({}):\n", names.len()));
        for name in names.iter().take(constants::PER_DIR) {
            out.push_str(&format!("  {name}\n"));
        }
        if names.len() > constants::PER_DIR {
            out.push_str(&format!("  +{}\n", names.len() - constants::PER_DIR));
        }
        out.push('\n');
    }
    if groups.len() > constants::TOTAL_DIR {
        out.push_str(&format!(
            "+{} more dirs\n",
            groups.len() - constants::TOTAL_DIR
        ));
    }
    Ok(serde_json::Value::String(
        out.trim_end_matches('\n').to_string(),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain() {
        assert_eq!(search_list(serde_json::json!("x")).unwrap(), "x");
    }
    #[test]
    fn list() {
        assert!(
            search_list(serde_json::json!("Result:\n- a/x"))
                .unwrap()
                .to_string()
                .contains("1 files")
        );
    }
    #[test]
    fn error() {
        assert!(search_list(serde_json::json!(1)).is_err());
    }
}
