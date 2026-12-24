//! The console page: `GET|DELETE /api/translator/console-logs` and `GET .../stream`
//! (src/app/api/translator/console-logs), and the line formats of src/sse/utils/logger.js.
//! Standalone only, behind the dashboard login. The lines are kept by `nr_jsw::console`.
//! Proof: rust/testkit/console-log-diff.mjs.
use std::convert::Infallible;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use nr_db::js;
use nr_jsw::console::{self, Change};
use serde_json::{Value, json};
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};

use super::nr_manage::{js_now, serve};
use crate::original::{self, Original};

const PING: Duration = Duration::from_secs(25);
/// Lines that come close together are sent as one event.
const BATCH: Duration = Duration::from_millis(100);

const DEBUG: u8 = 0;
const INFO: u8 = 1;
const WARN: u8 = 2;

fn shown(level: u8) -> bool {
    static LEVEL: OnceLock<u8> = OnceLock::new();
    let least = LEVEL.get_or_init(|| {
        let name = std::env::var("LOG_LEVEL").unwrap_or_default();
        match name.to_uppercase().as_str() {
            "DEBUG" => DEBUG,
            "WARN" => WARN,
            "ERROR" => 3,
            _ => INFO,
        }
    });
    level >= *least
}

/// `formatTime`: the local time.
pub(super) fn time() -> String {
    let (.., hour, minute, second) = js::local_parts(js_now());
    format!("{hour:02}:{minute:02}:{second:02}")
}

pub(super) fn debug(tag: &str, message: &str) {
    if shown(DEBUG) {
        println!("[{}] 🔍 [{tag}] {message}", time());
    }
}

pub(super) fn info(tag: &str, message: &str) {
    if shown(INFO) {
        println!("[{}] ℹ️  [{tag}] {message}", time());
    }
}

pub(super) fn warn(tag: &str, message: &str) {
    if shown(WARN) {
        eprintln!("[{}] ⚠️  [{tag}] {message}", time());
    }
}

pub(super) fn error(tag: &str, message: &str) {
    println!("[{}] ❌ [{tag}] {message}", time());
}

/// One line of a request; `tag` is its colored dot.
pub(super) fn line(tag: &str, symbol: &str, message: &str) {
    if shown(INFO) {
        error_line(tag, symbol, message);
    }
}

/// Shown at every level.
pub(super) fn error_line(tag: &str, symbol: &str, message: &str) {
    println!("[{}] {tag} {symbol} {message}", time());
}

/// `(message, data)` of a logger call as one text.
pub(super) fn with_data(args: &[Value]) -> String {
    let shown = |value: &Value| match value {
        Value::String(text) => text.clone(),
        value => js::stringify(value),
    };
    let known = args.iter().filter(|value| js::truthy(value));
    known.map(shown).collect::<Vec<_>>().join(" ")
}

/// `tagForSession`: the same dot for every line of one conversation.
pub(super) fn tag_for_session(seed: &str) -> &'static str {
    const TAGS: [&str; 8] = ["🟢", "🔵", "🟣", "🟡", "🟠", "🔴", "⚪", "🟤"];
    let hash = seed.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    TAGS[hash.unsigned_abs() as usize % TAGS.len()]
}

#[derive(Clone)]
enum Event {
    Line(Arc<str>),
    Clear,
}

/// Every change of the console, for all open pages.
static CHANGES: LazyLock<broadcast::Sender<Event>> = LazyLock::new(|| {
    console::watch(|change| {
        // An error only means that no page is open.
        let _ = CHANGES.send(match change {
            Change::Line(line) => Event::Line(line.into()),
            Change::Clear => Event::Clear,
        });
    });
    broadcast::channel(512).0
});

fn data(event: &Value) -> String {
    format!("data: {}\n\n", js::stringify(event))
}

struct Page {
    changes: broadcast::Receiver<Event>,
}

impl Page {
    /// Starts to listen and gives the lines so far; none is lost or sent twice in between.
    fn open() -> (Self, Vec<String>) {
        let changes = LazyLock::force(&CHANGES);
        console::read(|lines| {
            let changes = changes.subscribe();
            (Self { changes }, lines.iter().cloned().collect())
        })
    }

    /// Waits for the next events; `None` ends the stream.
    async fn next(&mut self) -> Option<String> {
        let first = match tokio::time::timeout(PING, self.changes.recv()).await {
            Err(_) => return Some(": ping\n\n".into()),
            Ok(Err(RecvError::Closed)) => return None,
            Ok(Err(RecvError::Lagged(_))) => return Some(self.again()),
            Ok(Ok(event)) => event,
        };
        tokio::time::sleep(BATCH).await;
        let (mut text, mut lines) = (String::new(), Vec::new());
        let mut event = Ok(first);
        loop {
            match event {
                Ok(Event::Line(line)) => lines.push(line.to_string()),
                Ok(Event::Clear) => {
                    lines.clear();
                    text = data(&json!({"type": "clear"}));
                }
                Err(TryRecvError::Lagged(_)) => return Some(self.again()),
                Err(_) => break,
            }
            event = self.changes.try_recv();
        }
        if !lines.is_empty() {
            text += &data(&json!({"type": "lines", "lines": lines}));
        }
        Some(text)
    }

    /// A page that was too slow gets the kept lines again.
    fn again(&mut self) -> String {
        let (page, logs) = Self::open();
        *self = page;
        data(&json!({"type": "init", "logs": logs}))
    }
}

async fn stream(req: Request) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    if let Some(original) = original.filter(|original| !original.is_standalone()) {
        return original::proxy(State(original), req).await;
    }
    let (page, logs) = Page::open();
    let first = (!logs.is_empty()).then(|| data(&json!({"type": "init", "logs": logs})));
    let stop = Box::pin(original::shutdown_signal());
    let events = futures_util::stream::unfold(
        (page, stop, first),
        |(mut page, mut stop, first)| async move {
            let event = match first {
                Some(first) => first,
                None => tokio::select! {
                    next = page.next() => next?,
                    // An open page must not hold the stop of the server up.
                    () = &mut stop => return None,
                },
            };
            Some((Ok::<_, Infallible>(Bytes::from(event)), (page, stop, None)))
        },
    );
    let headers = [
        (header::CONTENT_TYPE.as_str(), "text/event-stream"),
        (header::CACHE_CONTROL.as_str(), "no-cache, no-transform"),
        ("x-accel-buffering", "no"),
    ];
    (headers, Body::from_stream(events)).into_response()
}

pub async fn handle(req: Request) -> Response {
    if req.uri().path().ends_with("/stream") {
        return stream(req).await;
    }
    serve(req, |_, method, _, _| {
        if method == "DELETE" {
            console::clear();
            return (200, json!({"success": true}));
        }
        let logs = console::read(|lines| json!(lines));
        (200, json!({"success": true, "logs": logs}))
    })
    .await
}
