//! Finding and running the programs behind the token savers: `headroom`, Python, `npm`, `node`.
//! No shell is used, and no program gets the secrets of this server.
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::nr_cli_tools::is_program;

const SECRETS: [&str; 4] = [
    "JWT_SECRET",
    "API_KEY_SECRET",
    "MACHINE_ID_SALT",
    "INITIAL_PASSWORD",
];
/// Where installers put programs that the PATH of a background service often misses.
const FOLDERS: [&str; 8] = [
    "/usr/local/bin",
    "/opt/homebrew/bin",
    "/Library/Frameworks/Python.framework/Versions/3.13/bin",
    "/Library/Frameworks/Python.framework/Versions/3.12/bin",
    "/Library/Frameworks/Python.framework/Versions/3.11/bin",
    "/Library/Frameworks/Python.framework/Versions/3.10/bin",
    "/usr/bin",
    "/bin",
];
const STEP: Duration = Duration::from_millis(20);

pub(super) fn folders() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = FOLDERS.iter().map(PathBuf::from).collect();
    if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
        all.insert(6, Path::new(&home).join(".local/bin"));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    all.extend(std::env::split_paths(&path).filter(|folder| folder.is_absolute()));
    all
}

pub(super) fn find(name: &str) -> Option<PathBuf> {
    let mut found = folders().into_iter().map(|folder| folder.join(name));
    found.find(|path| is_program(path))
}

pub(super) fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    for name in SECRETS {
        command.env_remove(name);
    }
    if let Ok(path) = std::env::join_paths(folders()) {
        command.env("PATH", path);
    }
    command.stdin(Stdio::null());
    command.stdout(Stdio::null());
    command.stderr(Stdio::null());
    command
}

/// Waits for a program and stops it when the time is over.
pub(super) fn wait(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let end = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < end => thread::sleep(STEP),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Runs a program with `input` and answers what it printed, `None` when it failed or took too
/// long. Input and output have their own threads, so neither can block the other.
pub(super) fn output(
    mut command: Command,
    input: Option<Vec<u8>>,
    limit: Duration,
) -> std::io::Result<Option<String>> {
    command.stdout(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn()?;
    if let (Some(mut pipe), Some(input)) = (child.stdin.take(), input) {
        thread::spawn(move || pipe.write_all(&input));
    }
    let (send, receive) = mpsc::channel();
    if let Some(mut pipe) = child.stdout.take() {
        thread::spawn(move || {
            let mut text = Vec::new();
            let read = pipe.read_to_end(&mut text);
            send.send(read.map(|_| text))
        });
    }
    if !wait(&mut child, limit).is_some_and(|status| status.success()) {
        return Ok(None);
    }
    // The end of the output is there by now, unless a program it started holds the pipe.
    let text = receive.recv_timeout(Duration::from_secs(5));
    let text = text.ok().and_then(Result::ok);
    Ok(text.and_then(|text| String::from_utf8(text).ok()))
}

/// Makes a folder only this user can open.
pub(super) fn private_folder(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Opens a log only this user can read, new or to be continued.
pub(super) fn log_file(path: &Path, continued: bool) -> std::io::Result<File> {
    if let Some(folder) = path.parent() {
        private_folder(folder)?;
    }
    let mut options = OpenOptions::new();
    options.create(true);
    if continued {
        options.append(true);
    } else {
        options.write(true).truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// The last lines of a log, "" without one.
pub(super) fn tail(path: &Path, lines: usize) -> String {
    let text = match fs::read(path) {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                eprintln!("[SAVERS] {}: {error}", path.display());
            }
            return String::new();
        }
    };
    let all: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}
