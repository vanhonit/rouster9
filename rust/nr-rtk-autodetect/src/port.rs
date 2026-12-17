//! Rust port of `open-sse/rtk/autodetect.js`.
#![forbid(unsafe_code)]
use serde_json::{Value, json};

// Source: open-sse/rtk/constants.js:6 (DETECT_WINDOW), :43 (SMART_TRUNCATE_MIN_LINES), :46
// (READ_NUMBERED_MIN_HIT_RATIO).
const DETECT_WINDOW: usize = 1024;
const SMART_TRUNCATE_MIN_LINES: usize = 250;
const READ_NUMBERED_MIN_HIT_RATIO: f64 = 0.7;

fn marker(name: &str) -> Value {
    json!({"$function": name})
}

fn arg(v: Value) -> Result<String, String> {
    v.as_str().map(str::to_owned).ok_or_else(|| {
        "TypeError: text.split is not a function or its return value is not iterable".into()
    })
}

/// JS `\s` (and the set `String.prototype.trim` strips): WhiteSpace plus LineTerminator.
fn js_ws(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn trim_js(s: &str) -> &str {
    s.trim_matches(js_ws)
}

/// JS LineTerminator: where `^` and `$` match under the `m` flag.
fn line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The lines a `/m` regex sees: `^` at the input start and after every terminator, `$` at the
/// input end and before every terminator.
fn m_lines(s: &str) -> impl Iterator<Item = &str> {
    s.split(line_terminator)
}

/// `text.split("\n")`: LF only, empty pieces kept.
fn split_lf(s: &str) -> Vec<&str> {
    s.split('\n').collect()
}

/// The first `DETECT_WINDOW` UTF-16 code units, as `text.slice(0, DETECT_WINDOW)`.
fn utf16_head(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() > DETECT_WINDOW {
        String::from_utf16_lossy(&units[..DETECT_WINDOW])
    } else {
        s.to_owned()
    }
}

/// ASCII case-insensitive prefix: `/i` without `u` never folds a non-ASCII character to ASCII.
fn starts_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// autodetect.js:23 RE_GIT_LOG `/^[*|/\\ ]*commit [0-9a-f]{7,40}$/m`, for one m-line.
fn git_log_line(line: &str) -> bool {
    let rest = line.trim_start_matches(['*', '|', '/', '\\', ' ']);
    let Some(hash) = rest.strip_prefix("commit ") else {
        return false;
    };
    (7..=40).contains(&hash.len()) && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// autodetect.js:22 RE_GIT_STATUS, for one m-line.
fn git_status_line(line: &str) -> bool {
    line.starts_with("On branch ")
        || line.starts_with("nothing to commit")
        || line.starts_with("Changes not ")
        || line.starts_with("Changes to be ")
        || line.starts_with("Untracked files:")
}

/// `\s*` then `word` then `\s+` (and `\S` when `then_non_ws`), case-insensitive, from `s`.
fn ws_word_ws(s: &str, word: &str, then_non_ws: bool) -> bool {
    let s = s.trim_start_matches(js_ws);
    if !starts_ci(s, word) {
        return false;
    }
    let after = &s[word.len()..];
    let rest = after.trim_start_matches(js_ws);
    if rest.len() == after.len() {
        return false;
    }
    !then_non_ws || rest.chars().next().is_some_and(|c| !js_ws(c))
}

/// autodetect.js:25 RE_BUILD_OUTPUT (`/im`), anchored at one line start; `\s` may cross lines.
fn build_output_at(s: &str) -> bool {
    let added = starts_ci(s, "added ") && {
        let digits = s[6..].bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && starts_ci(&s[6 + digits..], " package")
    };
    starts_ci(s, "npm warn")
        || starts_ci(s, "npm error")
        || starts_ci(s, "npm err!")
        || starts_ci(s, "yarn warn")
        || starts_ci(s, "yarn error")
        || ws_word_ws(s, "compiling", true)
        || ws_word_ws(s, "downloading", true)
        || added
        || starts_ci(s, "[error]")
        || starts_ci(s, "build success")
        || starts_ci(s, "build failed")
        || ws_word_ws(s, "finished", false)
        || starts_ci(s, "successfully installed")
        || starts_ci(s, "successfully built")
        || starts_ci(s, "error:")
}

/// Every position where `^` matches under `m`: the input start and after each terminator.
fn line_starts(s: &str) -> impl Iterator<Item = &str> {
    std::iter::once(s).chain(
        s.char_indices()
            .filter(|(_, c)| line_terminator(*c))
            .map(move |(i, c)| &s[i + c.len_utf8()..]),
    )
}

/// autodetect.js:24 RE_PORCELAIN `/^[ MADRCU?!][ MADRCU?!] \S/m`, tested on one LF piece.
fn porcelain(l: &str) -> bool {
    m_lines(l).any(|line| {
        let c: Vec<char> = line.chars().take(4).collect();
        c.len() == 4
            && " MADRCU?!".contains(c[0])
            && " MADRCU?!".contains(c[1])
            && c[2] == ' '
            && !js_ws(c[3])
    })
}

/// filters/readNumbered.js:5 READ_NUMBERED_LINE_RE `/^\s*\d+\|/` (no `m`: input start only).
fn numbered(l: &str) -> bool {
    let t = l.trim_start_matches(js_ws);
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && t.as_bytes().get(digits) == Some(&b'|')
}

/// autodetect.js:89-97 isGrepLine.
fn grep_line(line: &str) -> bool {
    let Some(first) = line.find(':') else {
        return false;
    };
    let Some(second) = line[first + 1..].find(':').map(|i| first + 1 + i) else {
        return false;
    };
    let lineno = &line[first + 1..second];
    !lineno.is_empty() && lineno.bytes().all(|b| b.is_ascii_digit())
}

/// autodetect.js:99-109 isPathLike.
fn path_like(line: &str) -> bool {
    let t = trim_js(line);
    if t.is_empty() {
        return false;
    }
    let b = t.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        return true;
    }
    if t.contains(':') {
        return false;
    }
    t.starts_with('.') || t.starts_with('/') || t.contains('/')
}

/// autodetect.js:111-120 isMostlyPorcelain.
fn mostly_porcelain(head: &str) -> bool {
    let lines: Vec<&str> = split_lf(head)
        .into_iter()
        .filter(|l| !trim_js(l).is_empty())
        .collect();
    if lines.len() < 3 {
        return false;
    }
    let total = lines.len() as f64;
    let num_hits = lines.iter().filter(|l| numbered(l)).count();
    if num_hits as f64 / total >= 0.6 {
        return false;
    }
    let hits = lines.iter().filter(|l| porcelain(l)).count();
    hits as f64 / total >= 0.6
}

/// autodetect.js:122-133 isLineNumbered.
fn line_numbered(lines: &[&str]) -> bool {
    let mut hits = 0usize;
    let mut non_empty = 0usize;
    for l in lines.iter().take(100) {
        if l.is_empty() {
            continue;
        }
        non_empty += 1;
        if numbered(l) {
            hits += 1;
        }
    }
    if non_empty < 5 {
        return false;
    }
    hits as f64 / non_empty as f64 >= READ_NUMBERED_MIN_HIT_RATIO
}

/// filters/searchList.js:5 SEARCH_LIST_HEADER_RE
/// `/^Result of search in '[^']*' \(total (\d+) files?\):/` (no `m`: input start only).
fn search_list_header(head: &str) -> bool {
    let Some(rest) = head.strip_prefix("Result of search in '") else {
        return false;
    };
    let Some(quote) = rest.find('\'') else {
        return false;
    };
    let Some(rest) = rest[quote..].strip_prefix("' (total ") else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    let Some(rest) = rest[digits..].strip_prefix(" file") else {
        return false;
    };
    let rest = rest.strip_prefix('s').unwrap_or(rest);
    rest.starts_with("):")
}

/// autodetect.js:39-87 detectFilter.
fn detect(text: &str) -> Option<Value> {
    // autodetect.js:41.
    let head = utf16_head(text);
    // autodetect.js:43 RE_GIT_LOG.
    if m_lines(&head).any(git_log_line) {
        return Some(marker("gitLog"));
    }
    // autodetect.js:44 RE_GIT_DIFF, RE_GIT_DIFF_HUNK.
    if m_lines(&head).any(|l| l.starts_with("diff --git ") || l.starts_with("@@ ")) {
        return Some(marker("gitDiff"));
    }
    // autodetect.js:45 RE_GIT_STATUS.
    if m_lines(&head).any(git_status_line) {
        return Some(marker("gitStatus"));
    }
    // autodetect.js:48 RE_PYTEST.
    if head.contains("=== test session starts") {
        return Some(marker("pytest"));
    }
    // autodetect.js:49 isGoTestJson (filters/goTest.js:20).
    if nr_xlate_shared::rtk_filters_go_test::is_go_test_json(Value::String(head.clone()))
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return Some(marker("goTest"));
    }
    // autodetect.js:52 RE_BUILD_OUTPUT.
    if line_starts(&head).any(build_output_at) {
        return Some(marker("buildOutput"));
    }
    // autodetect.js:54.
    if mostly_porcelain(&head) {
        return Some(marker("gitStatus"));
    }
    // autodetect.js:56-57.
    let lines = split_lf(&head);
    let non_empty: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| !trim_js(l).is_empty())
        .collect();
    // autodetect.js:60-61.
    if non_empty.iter().take(5).any(|l| grep_line(l)) {
        return Some(marker("grep"));
    }
    // autodetect.js:64.
    if non_empty.len() >= 3 && non_empty.iter().all(|l| path_like(l)) {
        return Some(marker("find"));
    }
    // autodetect.js:67 RE_TREE_GLYPH `/[├└]──|│  /`.
    if head.contains("├──") || head.contains("└──") || head.contains("│  ") {
        return Some(marker("tree"));
    }
    // autodetect.js:70 RE_LS_TOTAL `/^total \d+$/m`, countMatches(head, RE_LS_ROW) >= 3.
    let total_line = |l: &str| {
        l.strip_prefix("total ")
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    };
    let ls_row = |l: &str| {
        let c: Vec<char> = l.chars().take(10).collect();
        c.len() == 10 && "-dlbcps".contains(c[0]) && c[1..].iter().all(|c| "rwx-".contains(*c))
    };
    if m_lines(&head).any(total_line) || m_lines(&head).filter(|l| ls_row(l)).count() >= 3 {
        return Some(marker("ls"));
    }
    // autodetect.js:73.
    if search_list_header(&head) {
        return Some(marker("searchList"));
    }
    // autodetect.js:76-78.
    if lines.len() >= SMART_TRUNCATE_MIN_LINES && line_numbered(&lines) {
        return Some(marker("readNumbered"));
    }
    // autodetect.js:81.
    if non_empty.len() >= 5 {
        return Some(marker("dedupLog"));
    }
    // autodetect.js:84.
    if split_lf(text).len() >= SMART_TRUNCATE_MIN_LINES {
        return Some(marker("smartTruncate"));
    }
    None
}

/// autodetect.js:33-36: DISABLED_FILTERS (constants.js:70-76) answer null.
fn filtered(v: Option<Value>) -> Option<Value> {
    match v {
        Some(Value::Object(o))
            if matches!(
                o.get("$function").and_then(Value::as_str),
                Some("gitLog" | "gitDiff" | "grep" | "readNumbered" | "smartTruncate")
            ) =>
        {
            None
        }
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
