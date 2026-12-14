//! Rust port of `open-sse/rtk/autodetect.js`.
#![forbid(unsafe_code)]
use serde_json::{Value, json};
const WINDOW: usize = 1024;
fn marker(name: &str) -> Value {
    json!({"$function": name})
}
fn arg(v: Value) -> Result<String, String> {
    v.as_str().map(str::to_owned).ok_or_else(|| {
        "TypeError: text.split is not a function or its return value is not iterable".into()
    })
}
fn grep_line(s: &str) -> bool {
    let mut p = s.splitn(3, ':');
    p.next().is_some()
        && p.next()
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        && p.next().is_some()
}
fn path_like(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && (t.starts_with('.')
            || t.starts_with('/')
            || t.contains('/')
            || (t.len() > 2
                && t.as_bytes()[1] == b':'
                && (t.as_bytes()[2] == b'/' || t.as_bytes()[2] == b'\\')))
        && (!t.contains(':')
            || (t.len() > 2
                && t.as_bytes()[1] == b':'
                && (t.as_bytes()[2] == b'/' || t.as_bytes()[2] == b'\\')))
}
fn detect(text: &str) -> Option<Value> {
    let head: String = text.chars().take(WINDOW).collect();
    if head
        .lines()
        .any(|l| l.trim_start().starts_with("commit ") && l.trim_start()[7..].len() >= 7)
    {
        return Some(marker("gitLog"));
    }
    if head
        .lines()
        .any(|l| l.starts_with("diff --git ") || l.starts_with("@@ "))
    {
        return Some(marker("gitDiff"));
    }
    if head.contains("On branch ")
        || head.contains("nothing to commit")
        || head.contains("Untracked files:")
        || head
            .lines()
            .any(|l| l.starts_with("Changes not ") || l.starts_with("Changes to be "))
    {
        return Some(marker("gitStatus"));
    }
    if head.contains("=== test session starts") {
        return Some(marker("pytest"));
    }
    if head.lines().any(|l| {
        l.starts_with("{\"Action\":")
            || l.starts_with("{\"Time\":")
            || l.starts_with("{\"Package\":")
    }) {
        return Some(marker("goTest"));
    }
    let build = head.lines().any(|l| {
        let t = l.trim_start().to_ascii_lowercase();
        t.starts_with("npm warn")
            || t.starts_with("npm error")
            || t.starts_with("npm err!")
            || t.starts_with("yarn warn")
            || t.starts_with("yarn error")
            || t.starts_with("compiling ")
            || t.starts_with("downloading ")
            || t.starts_with("added ")
            || t.starts_with("[error]")
            || t.starts_with("build success")
            || t.starts_with("build failed")
            || t.starts_with("finished ")
            || t.starts_with("successfully built")
            || t.starts_with("successfully installed")
            || t.starts_with("error:")
    });
    if build {
        return Some(marker("buildOutput"));
    }
    let lines: Vec<&str> = head.split('\n').filter(|l| !l.trim().is_empty()).collect();
    let numbered_hits = lines
        .iter()
        .filter(|l| {
            let t = l.trim_start();
            t.split_once('|')
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .count();
    let numbered_majority = numbered_hits as f64 / lines.len() as f64 >= 0.6;
    let porcelain = lines
        .iter()
        .filter(|l| {
            let b = l.as_bytes();
            b.len() >= 3
                && b" MADRCU?!".contains(&b[0])
                && b" MADRCU?!".contains(&b[1])
                && b[2] == b' '
        })
        .count();
    if !numbered_majority && lines.len() >= 3 && porcelain as f64 / lines.len() as f64 >= 0.6 {
        return Some(marker("gitStatus"));
    }
    if lines.iter().take(5).any(|l| grep_line(l)) {
        return Some(marker("grep"));
    }
    if lines.len() >= 3 && lines.iter().all(|l| path_like(l)) {
        return Some(marker("find"));
    }
    if head.contains("├──") || head.contains("└──") || head.contains("│  ") {
        return Some(marker("tree"));
    }
    if head
        .lines()
        .any(|l| l.trim() == "total 0" || l.trim_start().starts_with("total "))
        || head
            .lines()
            .filter(|l| {
                let chars: Vec<char> = l.chars().collect();
                l.len() >= 10
                    && "-dlbcps".contains(chars[0])
                    && chars[1..10].iter().all(|c| "rwx-".contains(*c))
            })
            .count()
            >= 3
    {
        return Some(marker("ls"));
    }
    if head.starts_with("Result of search in '") {
        return Some(marker("searchList"));
    }
    let numbered = head
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            t.split_once('|')
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .count();
    if head.lines().count() >= 250 && numbered as f64 / head.lines().count() as f64 >= 0.7 {
        return Some(marker("readNumbered"));
    }
    if lines.len() >= 5 {
        return Some(marker("dedupLog"));
    }
    if text.lines().count() >= 250 {
        return Some(marker("smartTruncate"));
    }
    None
}
fn filtered(v: Option<Value>) -> Option<Value> {
    match v {
        Some(Value::Object(o)) => match o.get("$function").and_then(Value::as_str) {
            Some("gitLog" | "gitDiff" | "grep" | "readNumbered" | "smartTruncate") => None,
            _ => Some(Value::Object(o)),
        },
        x => x,
    }
}
/// file.js:33
pub fn auto_detect_filter(text: Value) -> Result<Value, String> {
    Ok(filtered(detect(&arg(text)?)).unwrap_or(Value::Null))
}
/// file.js:39
pub fn detect_filter(text: Value) -> Result<Value, String> {
    Ok(detect(&arg(text)?).unwrap_or(Value::Null))
}
