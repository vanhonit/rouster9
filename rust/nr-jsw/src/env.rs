//! The process environment as the original reads it (ADR-034: the environment is an input).
//!
//! `process.cwd()`, `os.tmpdir()` and `process.platform` of a Node original. Under the
//! recorder's environment pin (`NROUTER_PIN_CWD`, `NROUTER_PIN_TMPDIR`, `NROUTER_PIN_PLATFORM`,
//! exported by `rust/testkit/env-pin.env`; the original sees them through
//! `rust/testkit/env-pin-register.mjs`) both sides read the same values; production never sets
//! them and reads the real environment.

use std::sync::OnceLock;

/// `process.cwd()`: the pinned value when the pin is set, else the current directory. Where
/// Node throws `ENOENT` for a deleted directory this returns `/`.
pub fn cwd() -> String {
    match std::env::var("NROUTER_PIN_CWD") {
        Ok(pinned) if !pinned.is_empty() => pinned,
        _ => std::env::current_dir()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/".to_owned()),
    }
}

/// Node's `os.tmpdir()` on POSIX: the first set of `TMPDIR`, `TMP`, `TEMP`, else `/tmp`; one
/// trailing slash is removed from a value longer than one character.
fn tmpdir_from(get: impl Fn(&str) -> Option<String>) -> String {
    for name in ["TMPDIR", "TMP", "TEMP"] {
        if let Some(value) = get(name)
            && !value.is_empty()
        {
            return strip_one_slash(&value);
        }
    }
    "/tmp".to_owned()
}

fn strip_one_slash(value: &str) -> String {
    match value.strip_suffix('/') {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => value.to_owned(),
    }
}

/// `os.tmpdir()`: the pinned value when the pin is set, else Node's rule over the real variables.
pub fn tmpdir() -> String {
    if let Ok(pinned) = std::env::var("NROUTER_PIN_TMPDIR")
        && !pinned.is_empty()
    {
        return pinned;
    }
    tmpdir_from(|name| std::env::var(name).ok())
}

/// `process.platform`: the pinned value when the pin is set, else Node's name of this operating
/// system (`std::env::consts::OS` calls macOS `macos` where Node says `darwin`).
pub fn platform() -> &'static str {
    static VALUE: OnceLock<String> = OnceLock::new();
    VALUE.get_or_init(|| {
        if let Ok(pinned) = std::env::var("NROUTER_PIN_PLATFORM")
            && !pinned.is_empty()
        {
            return pinned;
        }
        match std::env::consts::OS {
            "macos" => "darwin".to_owned(),
            "windows" => "win32".to_owned(),
            other => other.to_owned(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{strip_one_slash, tmpdir_from};

    #[test]
    fn tmpdir_follows_node_order_and_strips_one_slash() {
        let none = |_name: &str| None::<String>;
        assert_eq!(tmpdir_from(none), "/tmp");
        let tmp = |name: &str| (name == "TMP").then(|| "/var/tmp/".to_owned());
        assert_eq!(tmpdir_from(tmp), "/var/tmp");
        let empty_then_temp = |name: &str| (name == "TEMP").then(|| "/t".to_owned());
        assert_eq!(tmpdir_from(empty_then_temp), "/t");
        let root = |name: &str| (name == "TMPDIR").then(|| "/".to_owned());
        assert_eq!(tmpdir_from(root), "/");
    }

    #[test]
    fn a_root_path_keeps_its_slash() {
        assert_eq!(strip_one_slash("/"), "/");
        assert_eq!(strip_one_slash("//"), "/");
        assert_eq!(strip_one_slash("a//"), "a/");
    }
}
