//! `node-machine-id` 1.1.12 `machineIdSync(original)` (node_modules/node-machine-id/index.js),
//! ported statement by statement. It runs the same command through the same shell as Node's
//! `execSync`, so the raw id is byte-equal on every platform (ADR-024).

use std::io::{self, Write};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::host::Host;
use crate::js::is_js_whitespace;

#[derive(Debug)]
pub enum MachineIdError {
    /// `execSync` threw: the command could not start or exited non-zero.
    Exec(String),
    /// `expose` threw: the output did not have the expected shape
    /// (`undefined.split` in the original), or the platform has no command.
    Parse(String),
}

impl std::fmt::Display for MachineIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exec(m) | Self::Parse(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for MachineIdError {}

/// index.js:20-29 `isWindowsProcessMixedOrNativeArchitecture()`.
fn windows_process_architecture(host: &Host) -> &'static str {
    if host.platform != "win32" {
        return "";
    }
    // `process.env.hasOwnProperty('PROCESSOR_ARCHITEW6432')`: set counts, even empty.
    if host.arch == "ia32" && host.var("PROCESSOR_ARCHITEW6432").is_some() {
        return "mixed";
    }
    "native"
}

/// index.js:5-16 `guid[platform]`: the command for this platform, `None` when there is none.
pub fn command_for(host: &Host) -> Option<String> {
    let reg_bin_path = match windows_process_architecture(host) {
        "mixed" => r"%windir%\sysnative\cmd.exe /c %windir%\System32",
        "native" => r"%windir%\System32",
        // `win32RegBinPath['']` is undefined; the template prints "undefined".
        _ => "undefined",
    };
    match host.platform.as_str() {
        "darwin" => Some("ioreg -rd1 -c IOPlatformExpertDevice".into()),
        "win32" => Some(format!(
            r"{reg_bin_path}\REG.exe QUERY HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Cryptography /v MachineGuid"
        )),
        "linux" => Some(
            "( cat /var/lib/dbus/machine-id /etc/machine-id 2> /dev/null || hostname ) | head -n 1 || :"
                .into(),
        ),
        "freebsd" => Some("kenv -q smbios.system.uuid || sysctl -n kern.hostuuid".into()),
        _ => None,
    }
}

/// `/\=|\s+|\"/ig` and `/\r+|\n+|\s+/ig` replaced by '' (`\s` covers `\r` and `\n`).
fn strip(s: &str, also_eq_and_quote: bool) -> String {
    s.chars()
        .filter(|&c| !is_js_whitespace(c) && !(also_eq_and_quote && (c == '=' || c == '"')))
        .collect()
}

/// index.js:35-63 `expose(result)`.
pub fn expose(platform: &str, result: &str) -> Result<String, MachineIdError> {
    let missing = |what: &str| {
        MachineIdError::Parse(format!(
            "TypeError: Cannot read properties of undefined (reading '{what}')"
        ))
    };
    match platform {
        "darwin" => {
            // `.split('IOPlatformUUID')[1].split('\n')[0]`
            let after = result
                .split("IOPlatformUUID")
                .nth(1)
                .ok_or_else(|| missing("split"))?;
            let line = after.split('\n').next().unwrap_or("");
            Ok(strip(line, true).to_lowercase())
        }
        "win32" => {
            let after = result
                .split("REG_SZ")
                .nth(1)
                .ok_or_else(|| missing("replace"))?;
            Ok(strip(after, false).to_lowercase())
        }
        "linux" | "freebsd" => Ok(strip(result, false).to_lowercase()),
        other => Err(MachineIdError::Parse(format!(
            "Unsupported platform: {other}"
        ))),
    }
}

/// index.js:31-33 `hash(guid)`.
fn hash(guid: &str) -> String {
    hex::encode(Sha256::digest(guid.as_bytes()))
}

/// Node `execSync(command)`: run through the shell, stdout captured, stderr passed on to this
/// process's stderr, a throw on non-zero exit.
fn exec_sync(host: &Host, command: &str) -> Result<String, MachineIdError> {
    let mut cmd = shell_command(host, command);
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| MachineIdError::Exec(format!("Error: spawnSync {e}")))?;
    let _ = io::stderr().write_all(&output.stderr);
    if !output.status.success() {
        return Err(MachineIdError::Exec(format!(
            "Error: Command failed: {command} ({})",
            output.status
        )));
    }
    // `.toString()` decodes UTF-8, replacing invalid sequences.
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(windows))]
fn shell_command(_host: &Host, command: &str) -> Command {
    // Node: shell '/bin/sh', args ['-c', command].
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(command);
    cmd
}

#[cfg(windows)]
fn shell_command(host: &Host, command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    // Node: shell `process.env.ComSpec || 'cmd.exe'`, args `/d /s /c "<command>"`, passed
    // verbatim (windowsVerbatimArguments).
    let shell = host
        .var("ComSpec")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "cmd.exe".into());
    let mut cmd = Command::new(shell);
    cmd.raw_arg(format!("/d /s /c \"{command}\""));
    cmd
}

/// index.js:65-68 `machineIdSync(original)`.
pub fn machine_id_sync(host: &Host, original: bool) -> Result<String, MachineIdError> {
    // `execSync(undefined)` throws before `expose` for an unsupported platform.
    let command = command_for(host).ok_or_else(|| {
        MachineIdError::Exec("TypeError [ERR_INVALID_ARG_TYPE]: command is undefined".into())
    })?;
    let id = expose(&host.platform, &exec_sync(host, &command)?)?;
    Ok(if original { id } else { hash(&id) })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic outputs only (never this machine's real output).
    // node -e 'const r="| \"IOPlatformSerialNumber\" = \"X\"\n| \"IOPlatformUUID\" = \"AB-CD\"\n";
    //   console.log(r.split("IOPlatformUUID")[1].split("\n")[0].replace(/\=|\s+|\"/ig,"").toLowerCase())'
    //   => ab-cd
    #[test]
    fn expose_darwin() {
        let out = "| \"IOPlatformSerialNumber\" = \"X\"\n| \"IOPlatformUUID\" = \"AB-CD\"\n";
        assert_eq!(expose("darwin", out).ok().as_deref(), Some("ab-cd"));
        assert!(matches!(
            expose("darwin", "no uuid here"),
            Err(MachineIdError::Parse(_))
        ));
    }

    // "\u0085" is not `\s` in JS, "\ufeff" is.
    #[test]
    fn expose_uses_js_whitespace() {
        assert_eq!(
            expose("linux", "AB\u{feff}C\u{85}\n").ok().as_deref(),
            Some("abc\u{85}")
        );
    }

    #[test]
    fn expose_win32() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Cryptography\r\n    MachineGuid    REG_SZ    AAAA-BBBB\r\n\r\n";
        assert_eq!(expose("win32", out).ok().as_deref(), Some("aaaa-bbbb"));
        assert!(expose("win32", "nothing").is_err());
    }

    #[test]
    fn expose_linux_freebsd_and_other() {
        assert_eq!(
            expose("linux", " Fake-Id \n").ok().as_deref(),
            Some("fake-id")
        );
        assert_eq!(
            expose("freebsd", "UU-ID\r\n").ok().as_deref(),
            Some("uu-id")
        );
        assert!(matches!(
            expose("sunos", "x"),
            Err(MachineIdError::Parse(_))
        ));
    }

    #[test]
    fn windows_commands() {
        let native = Host::fixed("win32", "x64", &[], None);
        assert_eq!(
            command_for(&native).as_deref(),
            Some(
                r"%windir%\System32\REG.exe QUERY HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Cryptography /v MachineGuid"
            )
        );
        let mixed = Host::fixed("win32", "ia32", &[("PROCESSOR_ARCHITEW6432", "")], None);
        assert!(command_for(&mixed).is_some_and(|c| c.starts_with(r"%windir%\sysnative\cmd.exe")));
        assert!(command_for(&Host::fixed("sunos", "x64", &[], None)).is_none());
    }

    // node -e 'console.log(require("crypto").createHash("sha256").update("fake-id").digest("hex"))'
    #[test]
    fn hash_is_sha256_hex() {
        assert_eq!(
            hash("fake-id"),
            "9276eea0571c6f04bd31aa1c023df1d72291c95dbf7633619fb8b72ffe4b1fbf"
        );
    }
}
