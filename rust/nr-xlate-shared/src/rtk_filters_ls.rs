//! Rust port of `open-sse/rtk/filters/ls.js`.
#![forbid(unsafe_code)]

mod constants {
    // Source: open-sse/rtk/constants.js
    pub const LS_EXT_SUMMARY_TOP: usize = 5;
    pub const LS_NOISE_DIRS: [&str; 10] = [
        "node_modules",
        ".git",
        "target",
        "__pycache__",
        ".next",
        "dist",
        "build",
        ".cache",
        ".turbo",
        "vendor",
    ];
}

fn human_size(bytes: i64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1}M", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1}K", bytes as f64 / 1024.0)
    } else {
        format!("{bytes}B")
    }
}

fn parse_line(line: &str) -> Option<(char, i64, &str)> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let fields: Vec<(usize, &str)> = line.match_indices(char::is_whitespace).collect();
    for (start, _) in fields {
        let rest = &line[start..];
        let mut it = rest.split_whitespace();
        let month = it.next()?;
        if !months.contains(&month) {
            continue;
        }
        let day = it.next()?;
        if day.parse::<u32>().is_err() {
            continue;
        }
        let year = it.next()?;
        if !(year.parse::<u32>().is_ok() || year.len() == 5 && year.as_bytes()[2] == b':') {
            continue;
        }
        let before = line[..start].split_whitespace().collect::<Vec<_>>();
        if before.len() < 4 {
            return None;
        }
        let size = before
            .iter()
            .rev()
            .find_map(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        let name_start = start + rest.find(year)? + year.len();
        return Some((
            before[0].chars().next()?,
            size,
            line[name_start..].trim_start(),
        ));
    }
    None
}

/// Port of `ls` (`open-sse/rtk/filters/ls.js:34`).
pub fn ls(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let input = match input {
        serde_json::Value::String(v) => v,
        serde_json::Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'split')".into());
        }
        _ => {
            return Err(
                "TypeError: input.split is not a function or its return value is not iterable"
                    .into(),
            );
        }
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut exts: Vec<(String, usize)> = Vec::new();
    for line in input
        .split('\n')
        .filter(|line| !line.starts_with("total ") && !line.is_empty())
    {
        let Some((kind, size, name)) = parse_line(line) else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        if constants::LS_NOISE_DIRS.contains(&name) {
            dirs.push(name.to_string());
            continue;
        }
        if kind == 'd' {
            dirs.push(name.to_string());
        } else if kind == '-' || kind == 'l' {
            let ext = name
                .rfind('.')
                .filter(|i| *i > 0)
                .map(|i| &name[i..])
                .unwrap_or("no ext")
                .to_string();
            if let Some((_, count)) = exts.iter_mut().find(|(key, _)| *key == ext) {
                *count += 1;
            } else {
                exts.push((ext, 1));
            }
            files.push((name.to_string(), human_size(size)));
        }
    }
    if dirs.is_empty() && files.is_empty() {
        return Ok(serde_json::json!(input));
    }
    let mut out = String::new();
    for dir in &dirs {
        out.push_str(&format!("{dir}/\n"));
    }
    for (name, size) in &files {
        out.push_str(&format!("{name}  {size}\n"));
    }
    let mut summary = format!("\nSummary: {} files, {} dirs", files.len(), dirs.len());
    if !exts.is_empty() {
        let mut entries: Vec<_> = exts.iter().collect();
        entries.sort_by_key(|a| std::cmp::Reverse(a.1));
        let parts: Vec<_> = entries
            .iter()
            .take(constants::LS_EXT_SUMMARY_TOP)
            .map(|(e, c)| format!("{c} {e}"))
            .collect();
        summary.push_str(&format!(" ({})", parts.join(", ")));
        if exts.len() > constants::LS_EXT_SUMMARY_TOP {
            summary.push_str(&format!(
                ", +{} more",
                exts.len() - constants::LS_EXT_SUMMARY_TOP
            ));
            summary.push(')');
        }
    }
    out.push_str(&summary);
    Ok(serde_json::json!(out))
}

#[cfg(test)]
mod tests {
    use super::ls;
    #[test]
    fn passthrough() {
        assert_eq!(ls(serde_json::json!("x")).unwrap(), serde_json::json!("x"));
    }
    #[test]
    fn null() {
        assert!(ls(serde_json::Value::Null).is_err());
    }
    #[test]
    fn simple() {
        assert!(ls(serde_json::json!("-rw-r--r-- 1 u s 10 Jan 1 12:00 a.js")).is_ok());
    }
}
