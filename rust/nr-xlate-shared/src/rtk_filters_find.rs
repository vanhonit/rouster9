//! Rust port of `open-sse/rtk/filters/find.js`.
#![forbid(unsafe_code)]

mod constants {
    // Source: open-sse/rtk/constants.js
    pub const FIND_PER_DIR_MAX: usize = 10;
    pub const FIND_TOTAL_DIR_MAX: usize = 20;
}

/// Port of `find` (`open-sse/rtk/filters/find.js:5`).
pub fn find(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let input = match input {
        serde_json::Value::String(value) => value,
        serde_json::Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'split')".into());
        }
        _ => return Err("TypeError: input.split is not a function".into()),
    };
    let lines: Vec<&str> = input
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return Ok(serde_json::Value::String(input));
    }
    let mut groups: std::collections::BTreeMap<String, Vec<&str>> =
        std::collections::BTreeMap::new();
    for path in &lines {
        let last = path.rfind(['/', '\\']);
        let (dir, base) = match last {
            Some(index) => (&path[..index], &path[index + 1..]),
            None => (".", *path),
        };
        let dir = if dir.is_empty() { "/" } else { dir };
        groups.entry(dir.to_string()).or_default().push(base);
    }
    let mut out = format!("{} files in {} dirs:\n\n", lines.len(), groups.len());
    for (dir, files) in groups.iter().take(constants::FIND_TOTAL_DIR_MAX) {
        let label = dir.replace('\\', "/");
        let label = if label == "." {
            "./".to_string()
        } else {
            format!("{label}/")
        };
        out.push_str(&format!("{label}  ({})\n", files.len()));
        for file in files.iter().take(constants::FIND_PER_DIR_MAX) {
            out.push_str(&format!("  {file}\n"));
        }
        if files.len() > constants::FIND_PER_DIR_MAX {
            out.push_str(&format!(
                "  +{}\n",
                files.len() - constants::FIND_PER_DIR_MAX
            ));
        }
    }
    if groups.len() > constants::FIND_TOTAL_DIR_MAX {
        out.push_str(&format!(
            "\n+{} more dirs\n",
            groups.len() - constants::FIND_TOTAL_DIR_MAX
        ));
    }
    Ok(serde_json::Value::String(out))
}

#[cfg(test)]
mod tests {
    use super::find;
    #[test]
    fn plain_file() {
        assert!(find(serde_json::json!("x")).is_ok());
    }
    #[test]
    fn empty_input() {
        assert_eq!(
            find(serde_json::json!("\n")).unwrap(),
            serde_json::json!("\n")
        );
    }
    #[test]
    fn rejects_number() {
        assert!(find(serde_json::json!(1)).is_err());
    }
}
