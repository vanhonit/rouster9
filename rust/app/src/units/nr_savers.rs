//! The Token Saver page: src/app/api/{headroom,pxpipe}/** and src/lib/headroom/*.js. Standalone
//! only, behind the dashboard login. Proof: rust/testkit/saver-routes-diff.mjs.
//!
//! Stricter than the original: only this machine may start or install a program, a process is
//! stopped only when it is a Headroom proxy (a pid file can name a stranger by now), programs do
//! not see the secrets of this server, and Headroom's own page never gets the dashboard session.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use nr_chat_core::seams::SaverClients;
use nr_db::js;
use nr_savers::{FetchFailure, HeadroomFetch, PxpipeTransform};
use reqwest::{Url, redirect};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::nr_manage::{Answer, Refusal, call, finish, missing, serve};
use super::{nr_programs as programs, nr_pxpipe as pxpipe};
use crate::db::Database;
use crate::outbound;

const DEFAULT_URL: &str = "http://localhost:8787";
const DEFAULT_PORT: u16 = 8787;
const HERE: [&str; 4] = ["localhost", "127.0.0.1", "[::1]", "0.0.0.0"];
/// The extras that matter for a proxy, each with the packages that show it is there.
const EXTRAS: [(&str, [&str; 2]); 2] = [
    ("code", ["tree-sitter", "tree-sitter-language-pack"]),
    ("ml", ["torch", "huggingface-hub"]),
];
const PIP_TIME: Duration = Duration::from_secs(8);
const INSTALL_TIME: Duration = Duration::from_secs(1800);
const START_TIME: Duration = Duration::from_secs(8);
const STOP_TIME: Duration = Duration::from_secs(3);
const HEALTH_TIME: Duration = Duration::from_millis(1500);
const PAGE_TIME: Duration = Duration::from_secs(30);
const PROXY: &str = "/api/headroom/proxy";
/// One start, stop or installation at a time.
static WORKING: Mutex<()> = Mutex::new(());

fn failure(status: u16, error: impl Into<String>, code: Option<&str>) -> (u16, Value) {
    (status, json!({"error": error.into(), "code": code}))
}

// ---- Headroom

struct Headroom {
    folder: PathBuf,
    url: String,
    code_aware: bool,
    kompress: bool,
}

impl Headroom {
    fn new(database: &Database) -> Result<Self, Refusal> {
        let settings = call(database, "getSettings", &[])?;
        let url = settings["headroomUrl"]
            .as_str()
            .filter(|url| !url.is_empty());
        let other = std::env::var("HEADROOM_URL")
            .ok()
            .filter(|url| !url.is_empty());
        let url = url.map(str::to_owned).or(other);
        Ok(Self {
            folder: Path::new(&database.data_dir()).join("headroom"),
            url: url.unwrap_or_else(|| DEFAULT_URL.into()),
            code_aware: settings["headroomCodeAware"] == true,
            kompress: settings["headroomKompress"] != false,
        })
    }

    fn is_local(&self) -> bool {
        let url = Url::parse(&self.url).ok();
        url.is_some_and(|url| url.host_str().is_some_and(|host| HERE.contains(&host)))
    }

    fn port(&self) -> u16 {
        let port = Url::parse(&self.url).ok().and_then(|url| url.port());
        port.filter(|port| *port > 0).unwrap_or(DEFAULT_PORT)
    }

    fn pid_file(&self) -> PathBuf {
        self.folder.join("proxy.pid")
    }

    /// The proxy this server started, when it still runs.
    fn pid(&self) -> Option<u32> {
        let pid = fs::read_to_string(self.pid_file()).ok()?;
        pid.trim().parse().ok().filter(|pid| is_proxy(*pid))
    }

    fn answers(&self, handle: &Handle) -> bool {
        let Ok(client) = client(HEALTH_TIME) else {
            return false;
        };
        let url = format!("{}/health", self.url.strip_suffix('/').unwrap_or(&self.url));
        let answer = handle.block_on(client.get(url).send());
        answer.is_ok_and(|answer| answer.status().is_success())
    }

    fn start(&self, handle: &Handle) -> Result<Value, (u16, Value)> {
        let program = programs::find("headroom");
        let program = program
            .ok_or_else(|| failure(400, "Headroom CLI not installed", Some("NOT_INSTALLED")))?;
        if let Some(pid) = self.pid() {
            return Ok(json!({"success": true, "pid": pid, "alreadyRunning": true}));
        }
        let broken = |error: std::io::Error| {
            let error = format!("Failed to spawn headroom proxy: {error}");
            failure(500, error, Some("SPAWN_FAILED"))
        };
        let log = programs::log_file(&self.folder.join("proxy.log"), true).map_err(broken)?;
        let mut command = programs::command(&program);
        command.args(["proxy", "--port", &self.port().to_string()]);
        if self.code_aware {
            command.arg("--code-aware");
        }
        if !self.kompress {
            command.arg("--disable-kompress");
        }
        command.stdout(log.try_clone().map_err(broken)?);
        command.stderr(log);
        // Its own group: Ctrl+C in the terminal of this server does not reach it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(broken)?;
        let pid = child.id();
        fs::write(self.pid_file(), pid.to_string()).map_err(broken)?;
        self.wait_for(&mut child, handle).map_err(|error| {
            let _ = fs::remove_file(self.pid_file());
            failure(500, error, Some("EARLY_EXIT"))
        })?;
        // Someone has to read its end, or it stays as a zombie.
        thread::spawn(move || child.wait());
        Ok(json!({"success": true, "pid": pid, "alreadyRunning": false}))
    }

    /// Until it answers. A proxy that is only slow counts as started, as in the original.
    fn wait_for(&self, child: &mut Child, handle: &Handle) -> Result<(), String> {
        let end = Instant::now() + START_TIME;
        while Instant::now() < end {
            if let Ok(Some(status)) = child.try_wait() {
                let code = status.code().map_or("null".into(), |code| code.to_string());
                return Err(format!(
                    "headroom proxy exited early (code={code}) — see proxy.log"
                ));
            }
            if self.answers(handle) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Answers the pid that was stopped.
    fn stop(&self) -> Option<u32> {
        let pid = self.pid();
        if let Some(pid) = pid {
            signal(pid, "-TERM");
            let end = Instant::now() + STOP_TIME;
            while is_proxy(pid) && Instant::now() < end {
                thread::sleep(Duration::from_millis(100));
            }
            if is_proxy(pid) {
                signal(pid, "-KILL");
            }
        }
        let _ = fs::remove_file(self.pid_file());
        pid
    }
}

/// Whether the process runs `headroom proxy --port`: the number alone may belong to another one.
fn is_proxy(pid: u32) -> bool {
    let mut command = programs::command(Path::new("/bin/ps"));
    command.args(["-ww", "-o", "command=", "-p", &pid.to_string()]);
    let line = programs::output(command, None, Duration::from_secs(5));
    let line = line.ok().flatten().unwrap_or_default();
    line.split_once(" proxy --port ")
        .is_some_and(|(program, _)| {
            let file = Path::new(program)
                .file_name()
                .and_then(|name| name.to_str());
            file == Some("headroom")
        })
}

fn signal(pid: u32, name: &str) {
    let mut command = programs::command(Path::new("/bin/kill"));
    command.args([name, &pid.to_string()]);
    if let Err(error) = programs::output(command, None, Duration::from_secs(5)) {
        eprintln!("[HEADROOM] kill: {error}");
    }
}

/// `findPython310`: the Python that has Headroom, else the first one that is new enough.
fn python() -> Option<PathBuf> {
    let mut all = Vec::new();
    let headroom = programs::find("headroom");
    if let Some(program) = &headroom {
        // pipx links the program out of its own environment: look beside the real file first.
        let real = fs::canonicalize(program).ok();
        let places = [real.as_ref(), Some(program)].into_iter().flatten();
        for folder in places.filter_map(|program| program.parent()) {
            all.extend(["python3", "python3.13", "python"].map(|name| folder.join(name)));
        }
    }
    let names = [
        "python3.13",
        "python3.12",
        "python3.11",
        "python3.10",
        "python3",
        "python",
    ];
    for folder in programs::folders() {
        all.extend(names.map(|name| folder.join(name)));
    }
    let mut seen = Vec::new();
    let mut first = None;
    for path in all
        .into_iter()
        .filter(|path| super::nr_cli_tools::is_program(path))
    {
        if seen.contains(&path) || !is_new_enough(&path) {
            continue;
        }
        if headroom.is_none() {
            return Some(path);
        }
        if pip(&path, &["show", "headroom-ai"]).is_some() {
            return Some(path);
        }
        first.get_or_insert_with(|| path.clone());
        seen.push(path);
    }
    first
}

fn is_new_enough(python: &Path) -> bool {
    let mut command = programs::command(python);
    command.arg("--version");
    let text = programs::output(command, None, PIP_TIME).ok().flatten();
    let text = text.unwrap_or_default();
    let mut parts = text
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .split('.');
    let mut next = || {
        parts
            .next()
            .and_then(|part| part.trim().parse::<u32>().ok())
    };
    matches!((next(), next()), (Some(major), Some(minor)) if (major, minor) >= (3, 10))
}

fn pip(python: &Path, args: &[&str]) -> Option<String> {
    let mut command = programs::command(python);
    command.args(["-m", "pip"]).args(args);
    programs::output(command, None, PIP_TIME).ok().flatten()
}

/// `getInstalledHeadroomExtras`
fn installed(python: Option<&Path>) -> Value {
    let list = python.and_then(|python| {
        pip(
            python,
            &["list", "--format=json", "--disable-pip-version-check"],
        )
    });
    let list: Value = list
        .and_then(|list| serde_json::from_str(&list).ok())
        .unwrap_or_default();
    let list = list.as_array().map_or(&[][..], Vec::as_slice);
    let find = |name: &str| {
        let is = |package: &&Value| {
            let found = package["name"].as_str().unwrap_or_default();
            found.eq_ignore_ascii_case(name)
        };
        list.iter().find(is)
    };
    let headroom = find("headroom-ai");
    let has =
        |at: usize| headroom.is_some() && EXTRAS[at].1.iter().any(|name| find(name).is_some());
    let version = headroom.map(|package| package["version"].clone());
    json!({
        "installed": headroom.is_some(), "version": version,
        "extras": {"code": has(0), "ml": has(1)},
    })
}

fn headroom_status(database: &Database, handle: &Handle) -> Answer {
    let headroom = Headroom::new(database)?;
    let program = programs::find("headroom");
    let python = python();
    let extras = installed(python.as_deref().filter(|_| program.is_some()));
    let local = headroom.is_local();
    let answer = json!({
        "installed": program.is_some(), "path": program, "running": headroom.answers(handle),
        "python": python, "localUrl": local, "canStart": program.is_some() && local,
        "version": extras["version"], "extras": extras["extras"], "url": headroom.url,
        "managedPid": headroom.pid(),
    });
    Ok((200, answer))
}

fn start_headroom(database: &Database, handle: &Handle, again: bool) -> Answer {
    let headroom = Headroom::new(database)?;
    if !headroom.is_local() {
        let error = "External Headroom proxies must be started outside Rouster9";
        return Ok(failure(400, error, Some("EXTERNAL_PROXY")));
    }
    if again {
        headroom.stop();
    }
    Ok(headroom
        .start(handle)
        .map_or_else(|failed| failed, |answer| (200, answer)))
}

fn stop_headroom(database: &Database) -> Answer {
    let answer = match Headroom::new(database)?.stop() {
        Some(pid) => (200, json!({"stopped": true, "pid": pid})),
        None => (409, json!({"stopped": false, "reason": "not_running"})),
    };
    Ok(answer)
}

/// Installs or removes extras. Only names of `EXTRAS` ever reach pip.
fn change_extras(database: &Database, body: &[u8], add: bool) -> Answer {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let wanted = body["extras"].as_array().map_or(&[][..], Vec::as_slice);
    let chosen = wanted.iter().filter_map(|name| {
        EXTRAS
            .iter()
            .find(|(extra, _)| name.as_str() == Some(extra))
    });
    let chosen: Vec<_> = chosen.collect();
    let names: Vec<_> = chosen.iter().map(|(name, _)| *name).collect();
    let Some(python) = python() else {
        return Ok(failure(400, "Python >= 3.10 not found", Some("NO_PYTHON")));
    };
    let mut packages: Vec<&str> = chosen.iter().flat_map(|(_, packages)| *packages).collect();
    packages.dedup();
    let spec = format!(
        "headroom-ai[{}]",
        [&["proxy"], &names[..]].concat().join(",")
    );
    let (label, code, args) = if add {
        if programs::find("headroom").is_none() {
            let error = "headroom-ai not installed (run `pip install headroom-ai[proxy]` first)";
            return Ok(failure(400, error, Some("NOT_INSTALLED")));
        }
        (
            "install",
            "INSTALL_FAILED",
            vec!["install", "--upgrade", &spec],
        )
    } else {
        if packages.is_empty() {
            let error = "No valid extras to remove";
            return Ok(failure(400, error, Some("INVALID_EXTRAS")));
        }
        let args = [&["uninstall", "-y"], &packages[..]].concat();
        ("uninstall", "UNINSTALL_FAILED", args)
    };
    let log = Headroom::new(database)?.folder.join("install.log");
    let failed = |reason: String| {
        let error = format!("pip {label} {reason} — see headroom/install.log");
        Ok(failure(500, error, Some(code)))
    };
    let run = || {
        let log = programs::log_file(&log, false)?;
        let mut command = programs::command(&python);
        command.args(["-m", "pip"]).args(&args);
        command.stdout(log.try_clone()?);
        command.stderr(log);
        command.spawn()
    };
    let mut child = match run() {
        Ok(child) => child,
        Err(error) => return failed(format!("could not be started: {error}")),
    };
    match programs::wait(&mut child, INSTALL_TIME) {
        Some(status) if status.success() => {}
        Some(status) => {
            let code = status.code().map_or("null".into(), |code| code.to_string());
            return failed(format!("exited with code={code}"));
        }
        None => return failed("took too long".into()),
    }
    let mut answer = json!({"success": true, "code": 0});
    if add {
        js::set(&mut answer, "spec", json!(spec));
    } else {
        js::set(&mut answer, "removed", json!(packages));
    }
    // The state after it wins over the request, as in the original.
    for (name, value) in installed(Some(&python)).as_object().into_iter().flatten() {
        js::set(&mut answer, name, value.clone());
    }
    Ok((200, answer))
}

fn show_extras(database: &Database, query: &str) -> Answer {
    if query.split('&').any(|pair| pair == "log=1") {
        let log = Headroom::new(database)?.folder.join("install.log");
        return Ok((200, json!({"log": programs::tail(&log, 15)})));
    }
    let mut answer = json!({"available": EXTRAS.map(|(name, _)| name)});
    for (name, value) in installed(python().as_deref())
        .as_object()
        .into_iter()
        .flatten()
    {
        js::set(&mut answer, name, value.clone());
    }
    Ok((200, answer))
}

// ---- PXPipe

fn pxpipe_status(database: &Database, data: &Path) -> Answer {
    let settings = call(database, "getSettings", &[])?;
    let mut answer = pxpipe::status(data);
    for (name, value) in [
        ("enabled", json!(js::truthy(&settings["pxpipeEnabled"]))),
        (
            "autoInstall",
            json!(js::truthy(&settings["pxpipeAutoInstall"])),
        ),
        ("minChars", settings["pxpipeMinChars"].clone()),
        ("timeoutMs", settings["pxpipeTimeoutMs"].clone()),
    ] {
        js::set(&mut answer, name, value);
    }
    Ok((200, answer))
}

fn install_pxpipe(data: &Path) -> Answer {
    if let Err((error, code)) = pxpipe::install(data) {
        return Ok(failure(500, error, code));
    }
    let mut answer = pxpipe::install_info(data);
    js::set(&mut answer, "health", pxpipe::health(data));
    Ok((200, answer))
}

fn start_pxpipe(database: &Database, data: &Path, again: bool) -> Answer {
    if again {
        pxpipe::stop();
    }
    if !pxpipe::is_installed(data) {
        let settings = call(database, "getSettings", &[])?;
        if again || !js::truthy(&settings["pxpipeAutoInstall"]) {
            let status = if again { 500 } else { 409 };
            return Ok(failure(
                status,
                "PXPIPE is not installed",
                Some("NOT_INSTALLED"),
            ));
        }
        if let Err((error, code)) = pxpipe::install(data) {
            return Ok(failure(500, error, code));
        }
    }
    Ok(match pxpipe::load(data) {
        Ok(()) => (200, pxpipe::status(data)),
        Err(error) => failure(500, error, None),
    })
}

fn stop_pxpipe(data: &Path) -> Answer {
    let mut answer = json!({"stopped": pxpipe::stop()});
    for (name, value) in pxpipe::status(data).as_object().into_iter().flatten() {
        js::set(&mut answer, name, value.clone());
    }
    Ok((200, answer))
}

// ---- routes

fn run(
    database: &Database,
    handle: &Handle,
    local: bool,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
) -> Answer {
    let data = PathBuf::from(database.data_dir());
    let changes = !matches!(
        (method, path),
        ("GET", _) | (_, "/api/pxpipe/health" | "/api/pxpipe/stop")
    );
    if changes && !local {
        let error = "Only this machine may start or install programs";
        return Err(Refusal::Status(403, error.into()));
    }
    let _turn = match WORKING.try_lock() {
        _ if !changes => None,
        Ok(turn) => Some(turn),
        Err(std::sync::TryLockError::Poisoned(turn)) => Some(turn.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => {
            let error = "Another start, stop or installation is running";
            return Err(Refusal::Status(409, error.into()));
        }
    };
    let limit = || {
        let limit = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("limit="));
        let limit = limit.and_then(|limit| limit.parse::<usize>().ok());
        limit.filter(|limit| *limit > 0).unwrap_or(100).min(500)
    };
    match (method, path) {
        ("GET", "/api/headroom/status") => headroom_status(database, handle),
        ("POST", "/api/headroom/start") => start_headroom(database, handle, false),
        ("POST", "/api/headroom/restart") => start_headroom(database, handle, true),
        ("POST", "/api/headroom/stop") => stop_headroom(database),
        ("GET", "/api/headroom/extras") => show_extras(database, query),
        ("POST", "/api/headroom/extras") => change_extras(database, body, true),
        ("DELETE", "/api/headroom/extras") => change_extras(database, body, false),
        ("GET", "/api/pxpipe/status") => pxpipe_status(database, &data),
        ("GET" | "POST", "/api/pxpipe/health") => Ok((200, pxpipe::health(&data))),
        ("GET", "/api/pxpipe/stats") => Ok((200, pxpipe::stats(&data, limit()))),
        ("GET", "/api/pxpipe/logs") => {
            let events = pxpipe::events(&data);
            let events: Vec<_> = events.iter().rev().take(limit()).collect();
            Ok((
                200,
                json!({"installLog": pxpipe::install_log(&data), "events": events}),
            ))
        }
        ("POST", "/api/pxpipe/install") => install_pxpipe(&data),
        ("POST", "/api/pxpipe/start") => start_pxpipe(database, &data, false),
        ("POST", "/api/pxpipe/restart") => start_pxpipe(database, &data, true),
        ("POST", "/api/pxpipe/stop") => stop_pxpipe(&data),
        _ => Err(missing("Not found")),
    }
}

pub async fn handle(req: Request) -> Response {
    let local = crate::standalone::chat_local(&req);
    let handle = Handle::current();
    serve(req, move |database, method, uri, body| {
        let query = uri.query().unwrap_or_default();
        let answer = run(database, &handle, local, method, uri.path(), query, body);
        finish(answer, "run the token saver")
    })
    .await
}

fn client(limit: Duration) -> Result<reqwest::Client, String> {
    let client = reqwest::Client::builder().no_proxy();
    let client = outbound::through(client)?;
    let client = client.redirect(redirect::Policy::none()).timeout(limit);
    client.build().map_err(|error| error.to_string())
}

/// Headroom's own page and its data. The dashboard session stays here.
pub async fn page(req: Request) -> Response {
    let refuse = |status: StatusCode, error: &str| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, json!({"error": error}).to_string()).into_response()
    };
    let database = req.extensions().get::<Option<std::sync::Arc<Database>>>();
    let Some(database) = database.cloned().flatten() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let settings = tokio::task::spawn_blocking(move || Headroom::new(&database)).await;
    let Ok(Ok(headroom)) = settings else {
        return refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to read the settings",
        );
    };
    let url = Url::parse(&headroom.url).ok();
    let Some(mut url) = url.filter(|url| ["http", "https"].contains(&url.scheme())) else {
        let error = "Headroom URL must use http or https";
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, error);
    };
    // Only the path and the query come from the request, never the host.
    let path = req
        .uri()
        .path()
        .strip_prefix(PROXY)
        .unwrap_or("/")
        .to_owned();
    url.set_path(&path);
    url.set_query(req.uri().query());
    let accept = req.headers().get(header::ACCEPT).cloned();
    let fetch = async {
        let mut request = client(PAGE_TIME)?.get(url);
        if let Some(accept) = accept {
            request = request.header(header::ACCEPT, accept);
        }
        let answer = request
            .send()
            .await
            .map_err(|error| error.without_url().to_string())?;
        let status = answer.status();
        let kind = answer.headers().get(header::CONTENT_TYPE).cloned();
        let body = answer
            .bytes()
            .await
            .map_err(|error| error.without_url().to_string())?;
        Ok::<_, String>((status, kind, body))
    };
    let (status, kind, body) = match fetch.await {
        Ok(answer) => answer,
        Err(error) => {
            let error = format!("Headroom does not answer: {error}");
            return refuse(StatusCode::BAD_GATEWAY, &error);
        }
    };
    let is_html = kind.as_ref().and_then(|kind| kind.to_str().ok());
    let is_html = is_html.is_some_and(|kind| kind.contains("text/html"));
    let body = if path == "/dashboard" && is_html {
        Body::from(with_our_addresses(&String::from_utf8_lossy(&body)))
    } else {
        Body::from(body)
    };
    let mut answer = (status, body).into_response();
    if let Some(kind) = kind {
        answer.headers_mut().insert(header::CONTENT_TYPE, kind);
    }
    answer
}

/// `rewriteDashboardHtml`: the page asks for its data through this server.
fn with_our_addresses(html: &str) -> String {
    let paths = ["/stats", "/health", "/transformations/feed"];
    paths.iter().fold(html.to_owned(), |html, path| {
        html.replace(&format!("fetch('{path}"), &format!("fetch('{PROXY}{path}"))
    })
}

// ---- the savers of the live chat

/// Headroom and PXPipe for one request.
pub(super) struct LiveSavers {
    handle: Handle,
    data: PathBuf,
    /// What PXPipe did, for the request details the stream writes at its end.
    pub summary: Option<Value>,
}

impl LiveSavers {
    pub fn new(handle: Handle, database: &Database) -> Self {
        Self {
            handle,
            data: PathBuf::from(database.data_dir()),
            summary: None,
        }
    }
}

impl SaverClients for LiveSavers {
    fn headroom(&mut self) -> Option<&mut dyn HeadroomFetch> {
        Some(self)
    }
    fn pxpipe(&mut self) -> Option<&mut dyn PxpipeTransform> {
        if pxpipe::is_usable(&self.data) {
            Some(self)
        } else {
            None
        }
    }
    fn on_pxpipe(&mut self, provider: &str, model: &Value, summary: &Value) {
        let mut event = json!({"provider": provider, "model": model});
        if let (Some(event), Some(summary)) = (event.as_object_mut(), summary.as_object()) {
            event.extend(summary.clone());
        }
        pxpipe::append_event(&self.data, &event);
        self.summary = Some(summary.clone());
    }
}

impl HeadroomFetch for LiveSavers {
    fn post_json(
        &mut self,
        url: &str,
        body: String,
        limit: f64,
    ) -> Result<(u16, String), FetchFailure> {
        let failed = |message: String| FetchFailure {
            code: None,
            message,
        };
        let limit = Duration::try_from_secs_f64(limit / 1000.0).unwrap_or(PAGE_TIME);
        let client = client(limit).map_err(failed)?;
        let request = client
            .post(url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body);
        let answer = self.handle.block_on(async {
            let answer = request.send().await?;
            let status = answer.status().as_u16();
            Ok((status, answer.text().await?))
        });
        answer.map_err(|error: reqwest::Error| {
            let reason = if error.is_timeout() {
                "no answer in time".to_owned()
            } else if error.is_connect() {
                "Headroom could not be reached".to_owned()
            } else {
                error.without_url().to_string()
            };
            failed(reason)
        })
    }
}

impl PxpipeTransform for LiveSavers {
    fn transform(
        &mut self,
        body: &str,
        model: &Value,
        min_chars: f64,
        limit: f64,
    ) -> Result<Option<Value>, String> {
        let limit = Duration::try_from_secs_f64(limit / 1000.0).unwrap_or(PAGE_TIME);
        pxpipe::transform(&self.data, body, model, min_chars, limit)
    }
}
