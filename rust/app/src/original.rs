use std::ffi::OsString;
use std::io::Write;
use std::net::{Ipv6Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::peer::{self, PeerContext};

pub(crate) const ROOT: &str = match option_env!("RUST_ANYTHING_REPO") {
    Some(root) => root,
    None => concat!(env!("CARGO_MANIFEST_DIR"), "/../.."),
};
const RUN: &[&str] = &[
    "node",
    "/Users/honnguyen/Workspace/9router/rust/testkit/record-launcher.mjs",
];
/// The fallback log (`RUST_ANYTHING_FALLBACK_LOG`), named once in `startup`: production
/// refuses to start with it set, and this child never sees it (`env_remove` below).
const FALLBACK_LOG: &str = crate::startup::FALLBACK_LOG;
const READY: Option<&str> = Some("GET /api/health");

fn resolve(word: &str, port: u16) -> OsString {
    let word = word.replace("{port}", &port.to_string());
    if word.starts_with('-') {
        return word.into();
    }
    let path = Path::new(ROOT).join(&word);
    let looks_like_path = word.contains('/') || word.contains('\\') || path.is_file();
    if looks_like_path && path.exists() {
        return std::path::absolute(&path).unwrap_or(path).into_os_string();
    }
    word.into()
}

fn log() -> Option<std::fs::File> {
    let path = std::env::var_os(FALLBACK_LOG)?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// Tells `rust-anything app replay` this build counts its fallbacks, even when it makes none.
pub fn report_fallbacks() {
    let _ = log();
}

/// The original server, started on a free port of its own.
#[derive(Clone)]
pub struct Original {
    base: String,
    client: reqwest::Client,
    /// `None` is standalone (ADR-055): there is no Node original.
    child: Option<Arc<Running>>,
}

/// The original's process and the processes it started, stopped when the last handle goes.
struct Running {
    slot: Mutex<Option<Child>>,
    /// Set by every deliberate stop (`stop`, `shutdown`), so the production crash watcher
    /// (`watch_for_unexpected_exit`) can tell a child the front door stopped itself from
    /// one that died on its own.
    stopping: std::sync::atomic::AtomicBool,
}

/// How often the production crash watcher polls the child: an unexpected child death stops
/// the front door within this bound (plus the exit tail), never silently serving a ready
/// health answer with no child behind it.
pub(crate) const CRASH_POLL: Duration = Duration::from_millis(250);

/// How long a bounded stop waits for the child after SIGTERM before the
/// forced reap: bounded, so a shutdown never hangs on a child that ignores the signal.
pub(crate) const CHILD_GRACE: Duration = Duration::from_secs(5);

/// How long a reaped-leader group gets to empty itself before the force, and how
/// long the post-kill verification waits: members that honour the TERM leave within
/// milliseconds, so the settle only costs time when a descendant ignores it (and a
/// SIGKILLed member cannot survive the kill — what a final check can still see is a
/// zombie whose new parent init reaps).
const GROUP_SETTLE: Duration = Duration::from_millis(500);

impl Running {
    fn signal(&self, signal: &str) {
        if let Ok(slot) = self.slot.lock()
            && let Some(child) = slot.as_ref()
        {
            #[cfg(unix)]
            let _ = Command::new("kill")
                .args([signal, "--", &format!("-{}", child.id())])
                .stderr(Stdio::null())
                .status();
            #[cfg(windows)]
            if signal == "-KILL" {
                let _ = Command::new("taskkill")
                    .args(["/T", "/F", "/PID", &child.id().to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    fn exited(&self) -> Option<std::process::ExitStatus> {
        let mut slot = self.slot.lock().ok()?;
        slot.as_mut()?.try_wait().ok().flatten()
    }

    /// Whether the child handle is already taken and reaped: a later stop finds nothing to
    /// do and does not touch the group again.
    fn reaped(&self) -> bool {
        match self.slot.lock() {
            Ok(slot) => slot.is_none(),
            Err(error) => error.into_inner().is_none(),
        }
    }

    /// The child's process-group id (its own pid: every child spawns with
    /// `process_group(0)`), while the handle is still tracked.
    fn group_id(&self) -> Option<u32> {
        let slot = self.slot.lock().ok()?;
        slot.as_ref().map(|child| child.id())
    }

    /// `kill -0 -- -group`: true while some process still belongs to the group. The
    /// external `kill` is the mechanism `signal` already uses (the crate carries no
    /// libc dependency). A nonzero status is read as the group being empty: the group
    /// is ours, so no permission error can mask a living member.
    #[cfg(unix)]
    fn group_has_member(group: u32) -> bool {
        Command::new("kill")
            .args(["-0", "--", &format!("-{group}")])
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// `kill <signal> -- -group`: signals the whole group by id. `signal` reads the pid
    /// from the child handle — after the leader is reaped that slot is empty, so the
    /// group force must carry its id (the pid is the group id: the group outlives the
    /// handle).
    #[cfg(unix)]
    fn signal_group(group: u32, signal: &str) {
        let _ = Command::new("kill")
            .args([signal, "--", &format!("-{group}")])
            .stderr(Stdio::null())
            .status();
    }

    /// After the leader is reaped the group may still hold a descendant that ignored
    /// the TERM — the grace success proves the leader only, and the TERM went to the
    /// whole group. This gives the group a bounded settle to empty itself, then
    /// SIGKILLs what remains and gives it one more settle: a grace success that left
    /// a living descendant would orphan it (P2). True when a force was needed.
    #[cfg(unix)]
    fn ensure_group_empty(&self, group: u32) -> bool {
        if !Self::group_has_member(group) {
            return false;
        }
        let deadline = Instant::now() + GROUP_SETTLE;
        while Self::group_has_member(group) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !Self::group_has_member(group) {
            return false;
        }
        eprintln!(
            "lifecycle: the child's group held a member past the leader's exit; forcing the group empty"
        );
        Self::signal_group(group, "-KILL");
        let deadline = Instant::now() + GROUP_SETTLE;
        while Self::group_has_member(group) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if Self::group_has_member(group) {
            eprintln!(
                "lifecycle: a group member was still seen after the SIGKILL settle (a zombie its new parent reaps)"
            );
        }
        true
    }

    /// Polls up to `grace` for the child to exit, then reaps it. True when it was reaped
    /// within the bound; never sleeps past `grace`.
    fn reap_within(&self, grace: Duration) -> bool {
        let deadline = Instant::now().checked_add(grace);
        loop {
            if self.exited().is_some() {
                self.finish_reap();
                return true;
            }
            if !deadline.is_none_or(|d| Instant::now() < d) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Reaps the child after `exited` observed its status (`Child::wait` then returns it).
    fn finish_reap(&self) {
        if let Ok(mut slot) = self.slot.lock()
            && let Some(mut child) = slot.take()
        {
            let _ = child.wait();
        }
    }

    /// The forced reap: SIGKILL to the process group (grandchildren included), then the
    /// child handle, then the wait. The slot is taken either way, so a second stop of the
    /// same child is a no-op.
    fn force_kill_and_reap(&self) {
        self.signal("-KILL");
        if let Ok(mut slot) = self.slot.lock()
            && let Some(mut child) = slot.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop(&self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.force_kill_and_reap();
    }

    /// The bounded deliberate stop: SIGTERM to the process group, `grace` for the child to
    /// leave on its own, then the forced reap only if it is still there. True when reaped.
    /// On a platform with no TERM mechanism there is nothing to wait for: the forced reap
    /// runs at once. Exactly one caller owns a stop: the exit coordinator above lets a
    /// single caller into the sequence, so the loser-return path here only covers a stop
    /// racing an unrelated one (the crash watcher's force). A grace success still proves
    /// the leader only: before returning, the child's group is checked for a descendant
    /// that ignored the TERM and forced empty (`ensure_group_empty`).
    fn shutdown(&self, grace: Duration) -> bool {
        if self
            .stopping
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            )
            .is_err()
        {
            return self.reaped();
        }
        if self.reaped() {
            return true;
        }
        let group = self.group_id();
        #[cfg(unix)]
        {
            // Hold SIGINT/SIGTERM handlers across the grace: a second signal while the stop
            // is in flight must not hit the default disposition and kill this process
            // mid-reap, which would orphan the child the forced reap is about to clean up.
            // Registration needs the tokio runtime context — every production stop runs on
            // it; without one (unit tests) the stop just proceeds.
            let _signal_guards = tokio::runtime::Handle::try_current().is_ok().then(|| {
                (
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok(),
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok(),
                )
            });
            self.signal("-TERM");
            let started = Instant::now();
            if self.reap_within(grace) {
                // The leader is reaped; the group may hold a descendant that ignored the
                // TERM (the TERM reached the whole group). A settle runs only when a
                // member is seen, so the ordinary single-process child pays one extra
                // `kill -0` probe.
                if let Some(group) = group {
                    self.ensure_group_empty(group);
                }
                eprintln!(
                    "lifecycle: the Node child stopped within the grace ({:?} after the stop signal)",
                    started.elapsed()
                );
                return true;
            }
            eprintln!(
                "lifecycle: the Node child ignored the stop grace of {grace:?}; forcing the SIGKILL reap"
            );
            self.force_kill_and_reap();
            self.reaped()
        }
        #[cfg(not(unix))]
        {
            let _ = (grace, group);
            self.force_kill_and_reap();
            self.reaped()
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Set by Ctrl-C or SIGTERM, which the original also gets: SIGTERM only while it starts, so
/// once it serves, the open requests finish before it stops.
static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A port free on both loopback addresses.
fn free_port() -> u16 {
    for _ in 0..16 {
        let v4 = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = v4.local_addr().expect("a free port").port();
        match TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port))) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            _ => return port,
        }
    }
    panic!("no free loopback port");
}

fn http_client() -> reqwest::Client {
    // What Node answers goes to the client byte for byte, packed or not.
    reqwest::Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("an HTTP client")
}

impl Original {
    /// The test launcher's original: `record-launcher.mjs` from the repository root, exactly
    /// as the generated front door has always started it.
    pub async fn start() -> Self {
        let client = http_client();
        let (program, rest) = RUN.split_first().expect("the original's command");
        Self::spawn_and_wait(client, move |port| {
            let mut command = Command::new(resolve(program, port));
            command
                .args(rest.iter().map(|w| resolve(w, port)))
                .args(std::env::args_os().skip(1))
                .current_dir(ROOT)
                .env("PORT", port.to_string())
                .env_remove(FALLBACK_LOG)
                .env_remove(journal::ENV)
                .stdin(Stdio::null());
            command
        })
        .await
    }

    /// The production child (ADR-054): the Next standalone server started directly — never
    /// the test launcher — on a private ephemeral loopback port of its own. The child
    /// inherits the process environment (the operator's secrets included); `Command::env`
    /// touches this child only and mutates nothing in this process.
    pub async fn start_standalone(standalone_dir: &Path) -> Self {
        let client = http_client();
        let dir = standalone_dir.to_owned();
        Self::spawn_and_wait(client, move |port| {
            let mut command = Command::new("node");
            command
                .arg(crate::startup::STANDALONE_ENTRY)
                .current_dir(&dir)
                .env("PORT", port.to_string())
                .env("HOSTNAME", crate::startup::CHILD_HOSTNAME)
                .env("NODE_ENV", crate::startup::PRODUCTION)
                .env_remove(FALLBACK_LOG)
                .env_remove(journal::ENV)
                // Insurance: the production child never sees the test launcher's marker.
                .env_remove(crate::startup::SANDBOX)
                .stdin(Stdio::null());
            command
        })
        .await
    }

    /// One spawn attempt per free loopback port, then the readiness wait of the generated
    /// front door, shared by both modes: the child in its own process group, `GET /api/health`
    /// within the deadline, a retry when a port was taken under us.
    async fn spawn_and_wait(client: reqwest::Client, make: impl Fn(u16) -> Command) -> Self {
        let mut attempt = 0;
        'start: loop {
            attempt += 1;
            let port = free_port();
            let mut command = make(port);
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            #[cfg(unix)]
            let (mut interrupt, mut terminate) = {
                use tokio::signal::unix::{SignalKind, signal};
                (
                    signal(SignalKind::interrupt()).expect("a SIGINT handler"),
                    signal(SignalKind::terminate()).expect("a SIGTERM handler"),
                )
            };
            let running = Arc::new(Running {
                slot: Mutex::new(Some(command.spawn().expect("starting the original"))),
                stopping: std::sync::atomic::AtomicBool::new(false),
            });
            #[cfg(unix)]
            {
                let running = Arc::downgrade(&running);
                tokio::spawn(async move {
                    let signal = tokio::select! {
                        _ = interrupt.recv() => "-INT",
                        _ = terminate.recv() => "-TERM",
                    };
                    STOPPING.store(true, std::sync::atomic::Ordering::Relaxed);
                    if (signal == "-INT" || !STARTED.load(std::sync::atomic::Ordering::Relaxed))
                        && let Some(running) = running.upgrade()
                    {
                        running.signal(signal);
                    }
                });
            }
            let deadline = Instant::now().checked_add(Duration::from_secs(60));
            loop {
                let mut up = None;
                for host in ["127.0.0.1", "[::1]"] {
                    // Each attempt gets only the budget that is left, so a connect that never
                    // answers still honours `--ready-timeout`.
                    let left = deadline.map_or(Duration::from_secs(5), |d| {
                        d.saturating_duration_since(Instant::now())
                            .min(Duration::from_secs(5))
                    });
                    let answers = if let Some(request) = READY {
                        // A framework opens the port before its routes answer, so the configured
                        // request has to succeed: an open port alone is not ready.
                        let (method, path) = request.split_once(' ').unwrap_or(("GET", request));
                        let method = reqwest::Method::from_bytes(method.as_bytes())
                            .unwrap_or(reqwest::Method::GET);
                        let url = format!("http://{host}:{port}{path}");
                        left > Duration::ZERO
                            && tokio::time::timeout(left, client.request(method, url).send())
                                .await
                                .is_ok_and(|r| r.is_ok_and(|resp| resp.status().is_success()))
                    } else {
                        let ip = host.trim_matches(['[', ']']);
                        left > Duration::ZERO
                            && tokio::time::timeout(
                                left,
                                tokio::net::TcpStream::connect((ip, port)),
                            )
                            .await
                            .is_ok_and(|r| r.is_ok())
                    };
                    if answers {
                        up = Some(host);
                        break;
                    }
                }
                if STOPPING.load(std::sync::atomic::Ordering::Relaxed) {
                    panic!("stopped before the original listened on port {port}");
                }
                if let Some(status) = running.exited() {
                    let taken = std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
                        || std::net::TcpStream::connect((Ipv6Addr::LOCALHOST, port)).is_ok();
                    if taken && attempt < 3 {
                        continue 'start;
                    }
                    panic!("the original exited ({status}) before listening on port {port}");
                }
                if let Some(host) = up {
                    STARTED.store(true, std::sync::atomic::Ordering::Relaxed);
                    return Original {
                        base: format!("http://{host}:{port}"),
                        client,
                        child: Some(running),
                    };
                }
                if !deadline.is_none_or(|d| Instant::now() < d) {
                    panic!("the original did not listen on port {port}");
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }

    /// Standalone (ADR-055): no child is spawned and no request leaves for a Node original.
    pub fn standalone() -> Self {
        Original {
            base: String::new(),
            client: http_client(),
            child: None,
        }
    }

    pub fn is_standalone(&self) -> bool {
        self.child.is_none()
    }

    pub fn stop(&self) {
        if let Some(child) = &self.child {
            child.stop();
        }
    }

    /// The production stop: SIGTERM to the child's process group, `grace` to leave, then
    /// the forced reap only if needed (`Running::shutdown`). True when the child was reaped.
    pub fn shutdown(&self, grace: Duration) -> bool {
        self.child
            .as_ref()
            .is_none_or(|child| child.shutdown(grace))
    }

    /// Production crash containment: polls the child every `poll`. An exit the front door
    /// did not ask for — neither a deliberate stop (`Running::stopping`) nor a signal this
    /// process itself received (the `STOPPING` static, set by the startup signal
    /// forwarder) — kills whatever is left of the child's process group and reports through
    /// `on_crash` exactly once; a deliberate stop or a received signal silences the
    /// watcher, because the shutdown paths own the child from that moment. The report ends
    /// the process (see `production` in `main.rs`): the front door must not keep serving a
    /// ready health answer with no child behind it.
    pub fn watch_for_unexpected_exit(
        &self,
        poll: Duration,
        on_crash: impl FnOnce(&str) + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let running = self.child.clone();
        tokio::spawn(async move {
            // Standalone has no child to watch.
            let Some(running) = running else {
                return;
            };
            loop {
                tokio::time::sleep(poll).await;
                let Some(status) = running.exited() else {
                    continue;
                };
                if running.stopping.load(std::sync::atomic::Ordering::Relaxed)
                    || STOPPING.load(std::sync::atomic::Ordering::Relaxed)
                {
                    return;
                }
                // The child is gone on its own; nothing of its process group may survive it.
                running.force_kill_and_reap();
                on_crash(&format!("the Node child exited unexpectedly ({status})"));
                return;
            }
        })
    }

    pub fn wait_for_exit(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self
                .child
                .as_ref()
                .is_none_or(|child| child.exited().is_some())
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Writes the journal line off the async workers (the file system may be slow) and waits for it
/// before the answer goes out, so a client that has its answer finds the line written.
async fn journal_http(
    method: &str,
    target: &str,
    sent: &Option<axum::body::Bytes>,
    status: Option<u16>,
) {
    if let Some(sent) = sent {
        let (method, target, sent) = (method.to_string(), target.to_string(), sent.clone());
        let _ = tokio::task::spawn_blocking(move || {
            journal::record_http(&method, &target, &sent, status);
        })
        .await;
    }
}

/// ADR-055: what standalone answers where the hybrid would ask Node. `reason` names the
/// unported route or refusal; callers never pass a header, query or credential.
pub(crate) fn port_gap(reason: &str) -> Response {
    let body = serde_json::json!({"error": {
        "message": format!("not ported in standalone mode: {reason}"),
        "type": "not_implemented",
        "code": "rust_port_gap",
    }});
    (
        StatusCode::NOT_IMPLEMENTED,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// [`port_gap`] for a route of the dashboard: its pages show `error` as it is, and React fails on
/// anything but text there.
pub(crate) fn page_gap(what: &str) -> Response {
    let body = serde_json::json!({
        "error": format!("Not available in the Rust server yet: {what}"),
        "code": "rust_port_gap",
    });
    let kind = [(header::CONTENT_TYPE, "application/json")];
    (StatusCode::NOT_IMPLEMENTED, kind, body.to_string()).into_response()
}

/// Sends the request to the original and passes its answer through. Each call is one fallback.
/// Standalone has no original: it answers [`port_gap`] naming the method and path.
pub async fn proxy(State(original): State<Original>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if original.is_standalone() {
        let req = Request::from_parts(parts, body);
        return match crate::dashboard::page(&req).await {
            Some(page) => page,
            None => crate::standalone::unrouted(&req),
        };
    }
    let target = parts
        .uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_string();
    if let Some(mut file) = log() {
        let _ = writeln!(file, "{} {target}", parts.method);
    }
    let Ok(body) = axum::body::to_bytes(body, 64 * 1024 * 1024).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "front door: request body too large or unreadable",
        )
            .into_response();
    };
    let method = parts.method.to_string();
    let sent = journal::enabled().then(|| body.clone());
    let mut request = original
        .client
        .request(parts.method, format!("{}{target}", original.base))
        .body(body);
    let peer_context = parts.extensions.get::<PeerContext>().cloned();
    let conn_headers: Vec<String> = parts
        .headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    for (name, value) in &parts.headers {
        let lower = name.as_str().to_ascii_lowercase();
        let hop = peer::is_sensitive_forwarding_header(name)
            || matches!(
                lower.as_str(),
                "host"
                    | "connection"
                    | "keep-alive"
                    | "proxy-connection"
                    | "proxy-authenticate"
                    | "proxy-authorization"
                    | "te"
                    | "trailer"
                    | "transfer-encoding"
                    | "upgrade"
                    | "content-length"
            )
            || conn_headers.iter().any(|h| h == &lower);
        if !hop {
            request = request.header(name, value);
        }
    }
    if let Some(context) = peer_context.as_ref()
        && let Some(value) = peer::fallback_ip_header(context)
    {
        request = request.header("x-real-ip", value);
    }
    match request.send().await {
        Ok(answer) => {
            let status = answer.status();
            let mut response = Response::builder().status(status);
            for (name, value) in answer.headers() {
                if name != header::TRANSFER_ENCODING && name != header::CONNECTION {
                    response = response.header(name, value);
                }
            }
            // The body is streamed through, so the journal notes the status the original
            // announced: a body that breaks off later reaches the client under that status too.
            journal_http(&method, &target, &sent, Some(status.as_u16())).await;
            response
                .body(Body::new(reqwest::Body::from(answer)))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(e) => {
            journal_http(&method, &target, &sent, None).await;
            (
                StatusCode::BAD_GATEWAY,
                format!("front door: the original did not answer: {e}"),
            )
                .into_response()
        }
    }
}

#[allow(dead_code)]
mod journal {
    // The fallback journal of a generated front door. This one file is the whole writer: it is pasted
    // into the CLI and the HTTP front door (`include_str!`) and also included by the strict reader of
    // `obligations fallbacks`, which takes its bounds (`MAX_FILE`, `MAX_LINE`, the status range) from
    // here, so the writer never produces a line the reader refuses.
    //
    // It stays out of the way: when `RUST_ANYTHING_FALLBACK_JOURNAL` names no file nothing happens, and
    // when it does, every error is swallowed. The line is written once the original's outcome is known
    // (a command's exit code; a request's status, before its body streams through), in one
    // `write_all`, to a file opened for appending. Never the content of a stdin or a body, nor a
    // header: a length and a FNV-1a 64 digest. No `serde_json`: the generated crate does not have it.

    use std::ffi::OsString;
    use std::io::Write;

    pub const ENV: &str = crate::startup::FALLBACK_JOURNAL;
    /// A journal that already holds this much takes no more lines.
    pub const MAX_FILE: u64 = 1024 * 1024;
    /// A line longer than this is replaced by a `skipped` line.
    pub const MAX_LINE: usize = 64 * 1024;
    /// The HTTP statuses a line carries (hyper accepts 100 to 999). Any other status is written as no
    /// answer. The reader of `obligations fallbacks` takes its bounds from here.
    pub const HTTP_STATUS_MIN: u16 = 100;
    pub const HTTP_STATUS_MAX: u16 = 999;

    /// FNV-1a 64 as 16 lowercase hexadecimal digits.
    pub fn fnv(bytes: &[u8]) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    /// The file named by the variable, when it names one.
    fn target() -> Option<OsString> {
        std::env::var_os(ENV).filter(|path| !path.is_empty())
    }

    pub fn enabled() -> bool {
        target().is_some()
    }

    /// `text` as a JSON string: `"` and `\` escaped, characters below 0x20 as `\u00XX`, the rest as is.
    fn quote(text: &str, out: &mut String) {
        out.push('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
                c => out.push(c),
            }
        }
        out.push('"');
    }

    /// The line of one fallback of a command line. `stdin` is what the front door sent to the original,
    /// when it read it first.
    pub fn cli_line(args: &[OsString], stdin: Option<&[u8]>, status: u8) -> String {
        let mut lossy = false;
        let mut line = String::from("{\"v\":1,\"kind\":\"cli\",\"args\":[");
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                line.push(',');
            }
            match arg.to_str() {
                Some(text) => quote(text, &mut line),
                None => {
                    lossy = true;
                    quote(&arg.to_string_lossy(), &mut line);
                }
            }
        }
        line.push(']');
        if lossy {
            line.push_str(",\"lossy\":true");
        }
        if let Some(input) = stdin {
            line.push_str(&format!(
                ",\"stdin_bytes\":{},\"stdin_fnv\":\"{}\"",
                input.len(),
                fnv(input)
            ));
        }
        line.push_str(&format!(",\"status\":{status}}}"));
        bounded(line)
    }

    /// The line of one fallback of an HTTP request. `status` is absent when the original did not answer.
    pub fn http_line(method: &str, path: &str, body: &[u8], status: Option<u16>) -> String {
        if !path.starts_with('/') {
            return skipped(path.len(), path.as_bytes());
        }
        let status = status.filter(|s| (HTTP_STATUS_MIN..=HTTP_STATUS_MAX).contains(s));
        let mut line = String::from("{\"v\":1,\"kind\":\"http\",\"method\":");
        quote(method, &mut line);
        line.push_str(",\"path\":");
        quote(path, &mut line);
        if !body.is_empty() {
            line.push_str(&format!(
                ",\"body_bytes\":{},\"body_fnv\":\"{}\"",
                body.len(),
                fnv(body)
            ));
        }
        if let Some(status) = status {
            line.push_str(&format!(",\"status\":{status}"));
        }
        line.push('}');
        bounded(line)
    }

    /// The line standing for what was not written: its size and the FNV-1a 64 digest of it, so that two
    /// different fallbacks of one size are two different entries to the reader.
    fn skipped(bytes: usize, what: &[u8]) -> String {
        format!(
            "{{\"v\":1,\"kind\":\"skipped\",\"bytes\":{bytes},\"fnv\":\"{}\"}}",
            fnv(what)
        )
    }

    fn bounded(line: String) -> String {
        if line.len() > MAX_LINE {
            skipped(line.len(), line.as_bytes())
        } else {
            line
        }
    }

    /// Whether `file` is the file behind this process's stdout or stderr (same device and inode): a
    /// journal named like the redirected output would add its line to what the program prints.
    #[cfg(unix)]
    fn is_standard_stream(file: &std::fs::File) -> bool {
        use std::os::fd::AsFd;
        use std::os::unix::fs::MetadataExt;
        let Ok(mine) = file.metadata() else {
            return true;
        };
        [
            std::io::stdout().as_fd().try_clone_to_owned(),
            std::io::stderr().as_fd().try_clone_to_owned(),
        ]
        .into_iter()
        .flatten()
        .any(|fd| {
            std::fs::File::from(fd)
                .metadata()
                .is_ok_and(|m| m.dev() == mine.dev() && m.ino() == mine.ino())
        })
    }

    #[cfg(not(unix))]
    fn is_standard_stream(_file: &std::fs::File) -> bool {
        false
    }

    /// Appends `line` and a newline in one write to the regular file `path`, unless the journal is
    /// already full. Never opens anything else: a named pipe with no reader would hold the process, and
    /// `/dev/stdout` would add the line to the output. Every failure is swallowed.
    pub fn append_to(path: &std::ffi::OsStr, line: &str) {
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return,
        }
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let Ok(mut file) = options.open(path) else {
            return;
        };
        // The path may have changed between the two looks: judge what was opened.
        match file.metadata() {
            Ok(meta) if meta.is_file() && meta.len() < MAX_FILE => {}
            _ => return,
        }
        if is_standard_stream(&file) {
            return;
        }
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        let _ = file.write_all(&bytes);
    }

    fn append(line: &str) {
        if let Some(path) = target() {
            append_to(&path, line);
        }
    }

    /// One fallback of a command line, after the original returned `status`.
    pub fn record_cli(args: &[OsString], stdin: Option<&[u8]>, status: u8) {
        if enabled() {
            append(&cli_line(args, stdin, status));
        }
    }

    /// One fallback of an HTTP request, after the original answered `status` (or did not).
    pub fn record_http(method: &str, path: &str, body: &[u8], status: Option<u16>) {
        if enabled() {
            append(&http_line(method, path, body, status));
        }
    }
}

/// Ctrl-C or SIGTERM: stop taking requests and finish the open ones.
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("a SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_has_no_child_to_wait_for_or_stop() {
        let original = Original::standalone();
        assert!(original.is_standalone());
        assert!(original.wait_for_exit(Duration::ZERO));
        assert!(original.shutdown(Duration::ZERO));
        original.stop();
    }

    /// The child handle of a spawned test process, force-stopped when the test ends so a
    /// failing assertion cannot leak a sleeper into the process table.
    struct Guard(Arc<Running>);

    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.stop();
        }
    }

    /// Spawns `sh -c script` as a stand-in child in its own process group.
    fn spawn_child(script: &str) -> Guard {
        let mut command = Command::new("sh");
        command.args(["-c", script]).stdin(Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let running = Arc::new(Running {
            slot: Mutex::new(Some(command.spawn().expect("spawning the test child"))),
            stopping: std::sync::atomic::AtomicBool::new(false),
        });
        Guard(running)
    }

    /// Spawns a child whose `trap` is provably installed before the test proceeds: the
    /// script touches the marker after the trap line, and the test waits for the file. A
    /// TERM in the shell's first instants would hit the default disposition instead of the
    /// trap, which is exactly the race the sync removes.
    fn spawn_trapped_child(temp: &tempfile::TempDir, trap_line: &str) -> Guard {
        let marker = temp.path().join("trap-ready");
        let script = format!("{trap_line}\n: > {}\nsleep 30", marker.display());
        let guard = spawn_child(&script);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() {
            assert!(
                Instant::now() < deadline,
                "the test child never installed its trap"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        guard
    }

    fn wall_clock_limit() -> Duration {
        // The bounded waits in these tests are far under it; the limit only catches a hang.
        Duration::from_secs(5)
    }

    #[test]
    fn stop_kills_and_reaps_and_marks_the_child_deliberately_stopped() {
        let guard = spawn_child("sleep 30");
        assert!(!guard.0.reaped());
        assert!(!guard.0.stopping.load(std::sync::atomic::Ordering::Relaxed));
        guard.0.stop();
        assert!(guard.0.reaped());
        assert!(guard.0.stopping.load(std::sync::atomic::Ordering::Relaxed));
        // A second stop of the same child finds nothing and stays a no-op.
        guard.0.stop();
        assert!(guard.0.reaped());
    }

    #[test]
    fn shutdown_stops_a_child_that_honours_the_term_within_the_grace() {
        let temp = tempfile::tempdir().unwrap();
        let guard = spawn_trapped_child(&temp, "trap 'exit 0' TERM");
        let started = Instant::now();
        assert!(guard.0.shutdown(Duration::from_millis(400)));
        let elapsed = started.elapsed();
        assert!(
            elapsed < wall_clock_limit(),
            "an honouring child must not wait out the grace: {elapsed:?}"
        );
        assert!(guard.0.reaped());
    }

    #[test]
    fn shutdown_forces_the_reap_of_a_child_that_ignores_the_term() {
        let temp = tempfile::tempdir().unwrap();
        let guard = spawn_trapped_child(&temp, "trap '' TERM");
        let started = Instant::now();
        assert!(guard.0.shutdown(Duration::from_millis(400)));
        let elapsed = started.elapsed();
        // The grace was actually granted before the forced reap (bounded below), and the
        // wait did not run past it (bounded above).
        assert!(
            elapsed >= Duration::from_millis(350) && elapsed < wall_clock_limit(),
            "an ignoring child must consume the grace exactly once: {elapsed:?}"
        );
        assert!(guard.0.reaped());
    }

    #[test]
    fn shutdown_of_an_already_reaped_child_is_a_noop() {
        let guard = spawn_child("sleep 30");
        guard.0.stop();
        assert!(guard.0.shutdown(Duration::from_millis(400)));
        assert!(guard.0.reaped());
    }

    /// Runs one round of the crash watcher against a real child and classifies the death.
    /// `deliberate` stops the child through the front door's own path first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_watcher_reports_an_unexpected_child_death_once() {
        let guard = spawn_child("sleep 30");
        let original = Original {
            base: String::new(),
            client: http_client(),
            child: Some(Arc::clone(&guard.0)),
        };
        let (sender, receiver) = std::sync::mpsc::channel::<String>();
        let watcher =
            original.watch_for_unexpected_exit(Duration::from_millis(50), move |message| {
                let _ = sender.send(message.to_owned());
            });
        // The child dies with no deliberate stop and no signal to this process: unexpected.
        let pid = guard
            .0
            .slot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .expect("the child is still tracked")
            .id();
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        let report = receiver
            .recv_timeout(wall_clock_limit())
            .expect("the watcher must report an unexpected death");
        assert!(report.contains("unexpectedly"), "{report}");
        assert!(guard.0.reaped());
        // Exactly once: the watcher ends after the report.
        tokio::time::timeout(wall_clock_limit(), watcher)
            .await
            .expect("the watcher task must end after the report")
            .expect("the watcher task must not panic");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_watcher_silences_a_deliberate_stop() {
        let guard = spawn_child("sleep 30");
        let original = Original {
            base: String::new(),
            client: http_client(),
            child: Some(Arc::clone(&guard.0)),
        };
        let (sender, receiver) = std::sync::mpsc::channel::<String>();
        let _watcher =
            original.watch_for_unexpected_exit(Duration::from_millis(50), move |message| {
                let _ = sender.send(message.to_owned());
            });
        guard.0.shutdown(Duration::from_millis(400));
        assert!(guard.0.reaped());
        // No report within a full poll window ×4: a death the front door asked for is not
        // a crash, and the watcher must not turn the shutdown into a nonzero exit.
        assert!(
            receiver.recv_timeout(Duration::from_millis(400)).is_err(),
            "a deliberate stop must not be reported as an unexpected death"
        );
    }

    /// Serializes the coordinated-exit tests: the coordinator is process-wide and
    /// one-shot, exactly like production's signal delivery.
    static COORDINATION_TESTS: Mutex<()> = Mutex::new(());

    /// The grace success proves the leader only: a leader that dies on the TERM while a
    /// grandchild of its group ignores it must not be left behind by a success that only
    /// reaps the leader. The stop must notice the surviving member, force the group
    /// empty, and only then declare the success (P2: no orphan descendants).
    #[test]
    fn shutdown_reaps_a_descendant_the_term_grace_left_behind() {
        let temp = tempfile::tempdir().unwrap();
        // The inner shell ignores TERM; the outer dies on it. The marker proves the
        // inner's trap is installed before the stop signals the group, and the
        // precondition proves the group really holds the extra member.
        let marker = temp.path().join("inner-trap-ready");
        let script = format!(
            "sh -c 'trap \"\" TERM; : > {}; sleep 30' & wait",
            marker.display()
        );
        let guard = spawn_child(&script);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() {
            assert!(
                Instant::now() < deadline,
                "the test grandchild never installed its trap"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let group = guard.0.group_id().expect("the child is still tracked");
        assert!(
            Running::group_has_member(group),
            "precondition: the group exists before the stop"
        );
        let started = Instant::now();
        assert!(guard.0.shutdown(Duration::from_millis(400)));
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(350) && elapsed < wall_clock_limit(),
            "the group settle must stay bounded: {elapsed:?}"
        );
        assert!(guard.0.reaped());
        // The group must be empty now: the descendant was SIGKILLed; allow its zombie a
        // moment to be reaped by its new parent before calling it an orphan.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Running::group_has_member(group) {
            assert!(
                Instant::now() < deadline,
                "the descendant outlived the stop: an orphan"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The P2 shutdown-race regression: two callers of the coordinated exit race while
    /// the child ignores TERM. The owner's bounded stop runs the full grace and the
    /// forced reap; the joiner must not return — and neither caller must finish — until
    /// the child is reaped. The old path let the loser return at once and still end the
    /// process (`std::process::exit`), killing the owner mid-grace and orphaning the
    /// child; here the joiner only ever returns after the sequence has finished.
    #[test]
    fn the_coordinated_exit_lets_a_joiner_return_only_once_the_child_is_reaped() {
        let _turn = COORDINATION_TESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        crate::db::reset_coordination();
        let temp = tempfile::tempdir().unwrap();
        let guard = spawn_trapped_child(&temp, "trap '' TERM");
        let original = Original {
            base: String::new(),
            client: http_client(),
            child: Some(Arc::clone(&guard.0)),
        };
        let finishes: Mutex<Vec<i32>> = Mutex::new(Vec::new());
        let joiner_saw_reaped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Shadow with references so every spawned closure can be `move` while only
        // copying the borrows (Guard and Mutex are not Clone).
        let original = &original;
        let finishes = &finishes;
        let guard = &guard;
        std::thread::scope(|scope| {
            let owner = scope.spawn(move || {
                crate::db::coordinate_exit(
                    crate::db::ExitCall {
                        database: None,
                        original,
                        was_interrupt: false,
                        code: 7,
                        grace: Some(Duration::from_millis(400)),
                    },
                    || original.stop(),
                    |code| {
                        finishes
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(code)
                    },
                )
            });
            // The joiner starts only once the owner is provably inside its sequence
            // (the stop claim is taken — the owner is mid-grace on the ignoring child).
            let deadline = Instant::now() + Duration::from_secs(2);
            while !guard.0.stopping.load(std::sync::atomic::Ordering::Relaxed) {
                assert!(
                    Instant::now() < deadline,
                    "the owner never claimed the stop"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            let joiner_saw = Arc::clone(&joiner_saw_reaped);
            let joiner = scope.spawn(move || {
                let role = crate::db::coordinate_exit(
                    crate::db::ExitCall {
                        database: None,
                        original,
                        was_interrupt: false,
                        code: 9,
                        grace: Some(Duration::from_millis(400)),
                    },
                    || original.stop(),
                    |code| {
                        finishes
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(code)
                    },
                );
                joiner_saw.store(guard.0.reaped(), std::sync::atomic::Ordering::Relaxed);
                role
            });
            let owner_role = owner.join().expect("the owner thread");
            let joiner_role = joiner.join().expect("the joiner thread");
            assert_eq!(owner_role, crate::db::ExitRole::Owned);
            // Joined — never Forced: the joiner woke to a finished sequence, inside its
            // bound.
            assert_eq!(joiner_role, crate::db::ExitRole::Joined);
        });
        // The joiner returned only once the child was already reaped — the old path
        // returned with the child alive.
        assert!(
            joiner_saw_reaped.load(std::sync::atomic::Ordering::Relaxed),
            "the joiner returned while the child was still un-reaped"
        );
        // Exactly one finish, with the owner's code: the joiner's own code never ran.
        assert_eq!(
            *finishes.lock().unwrap_or_else(|e| e.into_inner()),
            vec![7],
            "exactly one finish (the owner's) may run"
        );
        assert!(guard.0.reaped());
    }

    /// A joiner whose owner never finishes inside its bound takes the forced fallback —
    /// the same sequence with the immediate stop — and the guarded publish keeps the
    /// exit single: when the owner finally finishes, its exit is skipped, so the
    /// process still ends exactly once and every caller stays bounded.
    #[test]
    fn a_joiner_past_its_bound_takes_the_forced_fallback_and_one_finish_wins() {
        let _turn = COORDINATION_TESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        crate::db::reset_coordination();
        let temp = tempfile::tempdir().unwrap();
        let guard = spawn_trapped_child(&temp, "trap '' TERM");
        let original = Original {
            base: String::new(),
            client: http_client(),
            child: Some(Arc::clone(&guard.0)),
        };
        let finishes: Mutex<Vec<i32>> = Mutex::new(Vec::new());
        let joiner_saw_reaped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Shadow with references so every spawned closure can be `move` while only
        // copying the borrows (Guard and Mutex are not Clone).
        let original = &original;
        let finishes = &finishes;
        let guard = &guard;
        std::thread::scope(|scope| {
            let owner = scope.spawn(move || {
                // A long grace: the owner stays mid-sequence past the joiner's bound.
                crate::db::coordinate_exit(
                    crate::db::ExitCall {
                        database: None,
                        original,
                        was_interrupt: false,
                        code: 7,
                        grace: Some(Duration::from_millis(1500)),
                    },
                    || original.stop(),
                    |code| {
                        finishes
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(code)
                    },
                )
            });
            let joiner_saw = Arc::clone(&joiner_saw_reaped);
            // The joiner starts only once the owner is provably the claimant (the stop
            // claim is taken — the owner is mid-grace), so the roles cannot swap under
            // load.
            let deadline = Instant::now() + Duration::from_secs(2);
            while !guard.0.stopping.load(std::sync::atomic::Ordering::Relaxed) {
                assert!(
                    Instant::now() < deadline,
                    "the owner never claimed the stop"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            let joiner = scope.spawn(move || {
                let role = crate::db::coordinate_exit_with_bound(
                    Duration::from_millis(150),
                    crate::db::ExitCall {
                        database: None,
                        original,
                        was_interrupt: false,
                        code: 9,
                        grace: Some(Duration::from_millis(1500)),
                    },
                    || original.stop(),
                    |code| {
                        finishes
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(code)
                    },
                );
                joiner_saw.store(guard.0.reaped(), std::sync::atomic::Ordering::Relaxed);
                role
            });
            let owner_role = owner.join().expect("the owner thread");
            let joiner_role = joiner.join().expect("the joiner thread");
            assert_eq!(owner_role, crate::db::ExitRole::Owned);
            assert_eq!(joiner_role, crate::db::ExitRole::Forced);
        });
        // The fallback stopped the child before the joiner returned.
        assert!(
            joiner_saw_reaped.load(std::sync::atomic::Ordering::Relaxed),
            "the forced fallback returned while the child was still un-reaped"
        );
        // One finish: the fallback's (it won the publish); the late owner's is skipped.
        assert_eq!(
            *finishes.lock().unwrap_or_else(|e| e.into_inner()),
            vec![9],
            "the guarded publish must keep the exit single"
        );
        assert!(guard.0.reaped());
    }
}
