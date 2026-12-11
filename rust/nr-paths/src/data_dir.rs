//! `src/lib/dataDir.js`: resolve the data directory once, at startup.

use std::fs;
use std::io;

use crate::host::Host;

/// dataDir.js:5
pub const APP_NAME: &str = "9router";

/// dataDir.js:7-12 `defaultDir()`.
pub fn default_dir(host: &Host) -> io::Result<String> {
    if host.platform == "win32" {
        // `process.env.APPDATA || path.join(os.homedir(), "AppData", "Roaming")`
        let base = match host.var("APPDATA").filter(|v| !v.is_empty()) {
            Some(appdata) => appdata,
            None => host.join(&[&host.homedir()?, "AppData", "Roaming"]),
        };
        return Ok(host.join(&[&base, APP_NAME]));
    }
    Ok(host.join(&[&host.homedir()?, &format!(".{APP_NAME}")]))
}

/// dataDir.js:14-35 `getDataDir()`. The original runs it once at import and exports the
/// result as `DATA_DIR`; an error it throws stops the app from starting, so the Rust app
/// treats an `Err` here as a startup failure.
pub fn get_data_dir(host: &Host) -> io::Result<String> {
    // `if (!configured)`: unset and "" both mean "use the default".
    let Some(configured) = host.var("DATA_DIR").filter(|v| !v.is_empty()) else {
        return default_dir(host);
    };

    // On Windows, ignore Unix-style absolute paths (e.g. /var/lib/...) that come
    // from a Linux-targeted .env or Docker config — they are not valid here.
    if host.platform == "win32" && configured.starts_with('/') {
        tracing::warn!(
            "{}",
            format!("[DATA_DIR] '{configured}' is a Unix path on Windows → fallback to default")
        );
        return default_dir(host);
    }

    // `fs.mkdirSync(configured, { recursive: true })`; the configured string is returned as
    // given, not normalized.
    match fs::create_dir_all(&configured) {
        Ok(()) => Ok(configured),
        // EACCES and EPERM are the two errors Rust reports as PermissionDenied.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            tracing::warn!(
                "{}",
                format!("[DATA_DIR] '{configured}' not writable → fallback ~/.{APP_NAME}")
            );
            default_dir(host)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // node -p 'require("path").win32.join(require("path").win32.join("C:\\Users\\u",
    //   "AppData","Roaming"),"9router")'  => C:\Users\u\AppData\Roaming\9router
    #[test]
    fn windows_default_without_appdata() {
        let host = Host::fixed("win32", "x64", &[("USERPROFILE", r"C:\Users\u")], None);
        assert_eq!(
            default_dir(&host).ok().as_deref(),
            Some(r"C:\Users\u\AppData\Roaming\9router")
        );
    }

    // `process.env.APPDATA || ...`: an empty APPDATA falls through to the home directory.
    #[test]
    fn windows_empty_appdata_falls_through() {
        let host = Host::fixed(
            "win32",
            "x64",
            &[("APPDATA", ""), ("USERPROFILE", r"C:\Users\u")],
            None,
        );
        assert_eq!(
            default_dir(&host).ok().as_deref(),
            Some(r"C:\Users\u\AppData\Roaming\9router")
        );
    }

    #[test]
    fn windows_unix_path_falls_back_without_mkdir() {
        let host = Host::fixed(
            "win32",
            "x64",
            &[("DATA_DIR", "/var/lib/9router"), ("APPDATA", r"D:\AppData")],
            None,
        );
        assert_eq!(
            get_data_dir(&host).ok().as_deref(),
            Some(r"D:\AppData\9router")
        );
    }

    #[test]
    fn unix_default_is_dot_dir_in_home() {
        let host = Host::fixed("linux", "x64", &[("HOME", "/home/u")], None);
        assert_eq!(
            get_data_dir(&host).ok().as_deref(),
            Some("/home/u/.9router")
        );
        let empty = Host::fixed(
            "linux",
            "x64",
            &[("HOME", "/home/u"), ("DATA_DIR", "")],
            None,
        );
        assert_eq!(
            get_data_dir(&empty).ok().as_deref(),
            Some("/home/u/.9router")
        );
    }
}
