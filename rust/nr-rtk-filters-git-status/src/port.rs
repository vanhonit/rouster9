//! Rust port of `open-sse/rtk/filters/gitStatus.js`.
#![forbid(unsafe_code)]

use serde_json::Value;

// file.js:11-127
pub fn git_status(input: Value) -> Result<Value, String> {
    let input = match input {
        Value::String(value) => value,
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'split')".into());
        }
        _ => return Err("TypeError: input.split is not a function".into()),
    };

    let lines: Vec<&str> = input.split('\n').collect();
    if lines.len() == 1 && lines[0].trim().is_empty() {
        return Ok(Value::String("Clean working tree".into()));
    }

    let mut branch = String::new();
    let mut staged_files = Vec::new();
    let mut modified_files = Vec::new();
    let mut untracked_files = Vec::new();
    let mut conflict_files = Vec::new();
    let mut in_untracked_section = false;

    for raw in lines {
        if raw.trim().is_empty() {
            in_untracked_section = false;
            continue;
        }
        if let Some(rest) = raw.strip_prefix("On branch ") {
            if let Some(name) = rest.split_whitespace().next() {
                branch = name.to_string();
            }
            continue;
        }
        if raw.starts_with("##") {
            branch = raw
                .strip_prefix("##")
                .unwrap_or("")
                .trim_start()
                .to_string();
            continue;
        }
        if raw.starts_with("Untracked files:") {
            in_untracked_section = true;
            continue;
        }
        if in_untracked_section {
            let path = raw.trim();
            if !path.starts_with('(') {
                untracked_files.push(path.to_string());
            }
            continue;
        }

        if is_porcelain_status(raw) {
            let x = raw.as_bytes()[0] as char;
            let y = raw.as_bytes()[1] as char;
            let file = raw[3..].to_string();
            if &raw[..2] == "??" {
                untracked_files.push(file);
                continue;
            }
            if "MADRC".contains(x) {
                staged_files.push(file.clone());
            } else if x == 'U' {
                conflict_files.push(file.clone());
            }
            if y == 'M' || y == 'D' {
                modified_files.push(file);
            }
            continue;
        }

        if let Some((kind, path)) = parse_long_status(raw) {
            match kind {
                "both modified" => conflict_files.push(path),
                "modified" | "deleted" => modified_files.push(path),
                "new file" | "renamed" => staged_files.push(path),
                _ => {}
            }
        }
    }

    let has_clean_marker = input.to_ascii_lowercase().contains("nothing to commit");
    if staged_files.is_empty()
        && modified_files.is_empty()
        && untracked_files.is_empty()
        && conflict_files.is_empty()
        && branch.is_empty()
        && !has_clean_marker
    {
        return Ok(Value::String(input));
    }

    let mut out = String::new();
    if !branch.is_empty() {
        out.push_str(&format!("* {branch}\n"));
    }
    append_files(&mut out, "+ Staged", &staged_files);
    append_files(&mut out, "~ Modified", &modified_files);
    append_files(&mut out, "? Untracked", &untracked_files);
    append_files(&mut out, "conflicts", &conflict_files);
    if staged_files.is_empty()
        && modified_files.is_empty()
        && untracked_files.is_empty()
        && conflict_files.is_empty()
    {
        out.push_str("clean — nothing to commit\n");
    }
    while out.ends_with('\n') {
        out.pop();
    }
    Ok(Value::String(out))
}

fn is_porcelain_status(raw: &str) -> bool {
    if raw.len() < 3 || raw.as_bytes()[2] != b' ' {
        return false;
    }
    let allowed = " MADRCU?!";
    allowed.contains(raw.as_bytes()[0] as char) && allowed.contains(raw.as_bytes()[1] as char)
}

fn parse_long_status(raw: &str) -> Option<(&str, String)> {
    let trimmed = raw.trim_start();
    let kinds = [
        "modified",
        "new file",
        "deleted",
        "renamed",
        "both modified",
    ];
    for kind in kinds {
        if let Some(rest) = trimmed.strip_prefix(kind)
            && let Some(rest) = rest.strip_prefix(':')
            && rest.starts_with(char::is_whitespace)
        {
            let path = rest.trim();
            if !path.is_empty() {
                return Some((kind, path.to_string()));
            }
        }
    }
    None
}

fn append_files(out: &mut String, label: &str, files: &[String]) {
    if files.is_empty() {
        return;
    }
    out.push_str(&format!("{label}: {} files\n", files.len()));
    for file in files {
        out.push_str(&format!("   {file}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::git_status;
    use serde_json::{Value, json};

    #[test]
    fn passthrough() {
        assert_eq!(git_status(json!("x")).unwrap(), json!("x"));
    }

    #[test]
    fn formats_porcelain() {
        let result = git_status(json!(" M a\n?? b")).unwrap();
        assert_eq!(
            result,
            json!("~ Modified: 1 files\n   a\n? Untracked: 1 files\n   b")
        );
    }

    #[test]
    fn null_throws() {
        assert!(git_status(Value::Null).is_err());
    }
}
