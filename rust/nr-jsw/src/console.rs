//! The console of the process: what is printed is also kept for the dashboard's console page
//! (src/lib/consoleLogBuffer.js). A crate whose lines belong there shadows the print macros with
//! [`out`] and [`err`] at the top of its root file; `std::eprintln!` stays terminal-only.
use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// `CONSOLE_LOG_CONFIG.maxLines`
pub const MAX_LINES: usize = 200;

pub enum Change<'a> {
    Line(&'a str),
    Clear,
}

struct Console {
    lines: VecDeque<String>,
    watcher: Option<fn(Change<'_>)>,
}

static CONSOLE: Mutex<Console> = Mutex::new(Console {
    lines: VecDeque::new(),
    watcher: None,
});

fn console() -> MutexGuard<'static, Console> {
    CONSOLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `str.replace(/\x1b\[[0-9;]*m/g, "")`
fn without_colors(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        plain.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        let end = code.find(|c: char| !c.is_ascii_digit() && c != ';');
        match end.filter(|end| code[*end..].starts_with('m')) {
            Some(end) => rest = &code[end + 1..],
            None => {
                plain.push_str("\x1b[");
                rest = code;
            }
        }
    }
    plain.push_str(rest);
    plain
}

fn keep(text: &str) {
    let line = without_colors(text);
    let mut console = console();
    if let Some(watcher) = console.watcher {
        watcher(Change::Line(&line));
    }
    console.lines.push_back(line);
    if console.lines.len() > MAX_LINES {
        console.lines.pop_front();
    }
}

/// `console.log`. A closed terminal is not an error.
pub fn out(text: &str) {
    keep(text);
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// `console.warn` and `console.error`
pub fn err(text: &str) {
    keep(text);
    let _ = writeln!(std::io::stderr(), "{text}");
}

pub fn clear() {
    let mut console = console();
    console.lines.clear();
    if let Some(watcher) = console.watcher {
        watcher(Change::Clear);
    }
}

/// `watcher` hears every change from now on. It runs under the lock: it must not block or print.
pub fn watch(watcher: fn(Change<'_>)) {
    console().watcher = Some(watcher);
}

/// Reads the kept lines; no line is added while `read` runs.
pub fn read<T>(read: impl FnOnce(&VecDeque<String>) -> T) -> T {
    read(&console().lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_go_and_other_text_stays() {
        for (text, plain) in [
            ("\x1b[36m[10:00:00] a\x1b[0m b", "[10:00:00] a b"),
            ("\x1b[1;32mé\x1b[m", "é"),
            ("\x1b[2Jx \x1b[", "\x1b[2Jx \x1b["),
            ("plain", "plain"),
        ] {
            assert_eq!(without_colors(text), plain);
        }
    }

    #[test]
    fn the_last_lines_are_kept_until_cleared() {
        for n in 0..MAX_LINES + 5 {
            keep(&n.to_string());
        }
        assert_eq!(read(|lines| lines.len()), MAX_LINES);
        assert_eq!(read(|lines| lines[0].clone()), "5");
        clear();
        assert_eq!(read(VecDeque::len), 0);
    }
}
