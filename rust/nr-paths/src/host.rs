//! What the originals read from the process: `process.platform`, `process.arch`,
//! `process.env`, `os.homedir()`, and `path.join` for that platform.
//!
//! The app uses [`Host::current`]; tests use [`Host::fixed`] to run the win32/linux/freebsd
//! branches on any machine.

use std::collections::HashMap;
use std::io;

use crate::{node_path_posix, node_path_win32};

#[derive(Debug, Clone)]
enum EnvSource {
    Process,
    Fixed {
        vars: HashMap<String, String>,
        home: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Host {
    /// `process.platform`: darwin, win32, linux, freebsd, openbsd, sunos, aix, android.
    pub platform: String,
    /// `process.arch`: arm64, x64, ia32, arm, ...
    pub arch: String,
    env: EnvSource,
}

/// `process.platform` for the platform this binary was built for.
fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        "solaris" | "illumos" => "sunos",
        other => other,
    }
}

/// `process.arch` for the architecture this binary was built for.
fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        "powerpc" => "ppc",
        "powerpc64" => "ppc64",
        other => other,
    }
}

impl Host {
    pub fn current() -> Self {
        Self {
            platform: node_platform().into(),
            arch: node_arch().into(),
            env: EnvSource::Process,
        }
    }

    /// A host with a fixed environment and home directory, for tests.
    pub fn fixed(platform: &str, arch: &str, vars: &[(&str, &str)], home: Option<&str>) -> Self {
        Self {
            platform: platform.into(),
            arch: arch.into(),
            env: EnvSource::Fixed {
                vars: vars
                    .iter()
                    .map(|(k, v)| ((*k).into(), (*v).into()))
                    .collect(),
                home: home.map(Into::into),
            },
        }
    }

    /// `process.env[name]`: `None` when unset; an empty value is `Some("")`.
    pub fn var(&self, name: &str) -> Option<String> {
        match &self.env {
            EnvSource::Process => std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()),
            EnvSource::Fixed { vars, .. } => vars.get(name).cloned(),
        }
    }

    /// `os.homedir()`. libuv returns `HOME` (Windows: `USERPROFILE`) whenever the variable is
    /// set, even to an empty string, and asks the OS only when it is unset; `os.homedir()`
    /// throws when both fail.
    pub fn homedir(&self) -> io::Result<String> {
        let var = if self.platform == "win32" {
            "USERPROFILE"
        } else {
            "HOME"
        };
        if let Some(home) = self.var(var) {
            return Ok(home);
        }
        let fallback = match &self.env {
            // The variable is unset here, so std asks the OS (passwd entry, or the Windows
            // profile directory), as libuv does.
            EnvSource::Process => std::env::home_dir().map(|p| p.to_string_lossy().into_owned()),
            EnvSource::Fixed { home, .. } => home.clone(),
        };
        fallback.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "uv_os_homedir"))
    }

    /// `path.join` for this platform (`path` is `path.win32` on Windows, else `path.posix`).
    pub fn join(&self, parts: &[&str]) -> String {
        if self.platform == "win32" {
            node_path_win32::join(parts)
        } else {
            node_path_posix::join(parts)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_home_is_used_as_is() {
        let host = Host::fixed("linux", "x64", &[("HOME", "")], Some("/home/fallback"));
        assert_eq!(host.homedir().ok().as_deref(), Some(""));
    }

    #[test]
    fn unset_home_asks_the_os() {
        let host = Host::fixed("linux", "x64", &[], Some("/home/fallback"));
        assert_eq!(host.homedir().ok().as_deref(), Some("/home/fallback"));
        let none = Host::fixed("linux", "x64", &[], None);
        assert!(none.homedir().is_err());
    }

    #[test]
    fn windows_reads_userprofile() {
        let host = Host::fixed("win32", "x64", &[("USERPROFILE", r"C:\Users\u")], None);
        assert_eq!(host.homedir().ok().as_deref(), Some(r"C:\Users\u"));
    }
}
