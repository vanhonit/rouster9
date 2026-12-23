//! The process environment as the original reads it (ADR-034: the environment is an input).
//!
//! `process.cwd()`, `os.tmpdir()`, `process.platform`, `os.arch()` and `process.version` of a Node
//! original. Under the recorder's environment pin (`NROUTER_PIN_CWD`, `NROUTER_PIN_TMPDIR`,
//! `NROUTER_PIN_PLATFORM`, `NROUTER_PIN_ARCH`, `NROUTER_PIN_NODE_VERSION`, exported by
//! `rust/testkit/env-pin.env`; the original sees them through
//! `rust/testkit/env-pin-register.mjs`) both sides read the same values; production never sets
//! them and reads the real environment (`node_version()`: the reference Node's).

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

fn arch_from(rust_arch: &'static str) -> &'static str {
    match rust_arch {
        "x86" => "ia32",
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "loongarch64" => "loong64",
        "powerpc" => "ppc",
        "powerpc64" => "ppc64",
        other => other,
    }
}

/// `os.arch()`: the pinned value when the pin is set, else Node's name of this CPU
/// (`std::env::consts::ARCH` calls x64 `x86_64` where Node says `x64`). ADR-042.
pub fn arch() -> &'static str {
    static VALUE: OnceLock<String> = OnceLock::new();
    VALUE.get_or_init(|| {
        if let Ok(pinned) = std::env::var("NROUTER_PIN_ARCH")
            && !pinned.is_empty()
        {
            return pinned;
        }
        arch_from(std::env::consts::ARCH).to_owned()
    })
}

/// The Node version the reference runs on, `process.version` of the original. The port has no
/// Node: a header the original derives from it (`X-PLATFORM-VERSION` of `shared/clineAuth.js`)
/// carries the reference runtime's value, `v24.19.0` (rust/HANDOFF.md), unless the pin is set.
/// ADR-042.
pub const REFERENCE_NODE_VERSION: &str = "v24.19.0";

fn node_version_from(pinned: Option<&str>) -> &str {
    match pinned {
        Some(value) if !value.is_empty() => value,
        _ => REFERENCE_NODE_VERSION,
    }
}

/// `process.version`: the pinned value when the pin is set, else the reference Node's version.
pub fn node_version() -> &'static str {
    static VALUE: OnceLock<String> = OnceLock::new();
    VALUE.get_or_init(|| {
        node_version_from(std::env::var("NROUTER_PIN_NODE_VERSION").ok().as_deref()).to_owned()
    })
}

/// The app version the original reads from the repository `package.json` (appConstants.js:258,
/// clineAuth.js:3). A literal: every gated crate depends on this one and the gate refuses a file
/// read from outside the crate. The app's test `upstream_version_matches_the_package` fails when
/// it goes stale.
pub const APP_VERSION: &str = "0.6.3";

/// See [`APP_VERSION`].
pub fn app_version() -> &'static str {
    APP_VERSION
}

#[cfg(test)]
mod tests {
    use super::{
        REFERENCE_NODE_VERSION, arch_from, node_version_from, strip_one_slash, tmpdir_from,
    };

    #[test]
    fn arch_uses_node_names() {
        assert_eq!(arch_from("aarch64"), "arm64");
        assert_eq!(arch_from("x86_64"), "x64");
        assert_eq!(arch_from("x86"), "ia32");
        assert_eq!(arch_from("arm"), "arm");
        assert_eq!(arch_from("riscv64"), "riscv64");
    }

    #[test]
    fn node_version_is_the_reference_unless_pinned() {
        assert_eq!(node_version_from(None), REFERENCE_NODE_VERSION);
        assert_eq!(node_version_from(Some("")), REFERENCE_NODE_VERSION);
        assert_eq!(node_version_from(Some("v22.1.0")), "v22.1.0");
    }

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
