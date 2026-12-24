//! The optional PXPipe package: src/lib/pxpipe/*.js. It lives in `<data>/pxpipe` and runs in a
//! Node process of its own for each request (`pxpipe_runner.mjs`), so "running" means that this
//! server may use it, not that a program is there all the time.
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use nr_db::js;
use serde_json::{Map, Value, json};

use super::nr_manage::js_now;
use super::nr_programs as programs;

const PACKAGE: &str = "pxpipe-proxy";
const RUNNER: &str = include_str!("pxpipe_runner.mjs");
const INSTALL_TIME: Duration = Duration::from_secs(300);
const TEST_TIME: Duration = Duration::from_secs(20);
const MAX_EVENTS: u64 = 5 * 1024 * 1024;
const DAY: i64 = 86_400_000;
const TIMELINE_DAYS: i64 = 30;

/// When it was started, 0 when it is not.
static STARTED: AtomicI64 = AtomicI64::new(0);
/// Stopped by the user: then a request does not start it.
static STOPPED: AtomicBool = AtomicBool::new(false);
static INSTALLING: AtomicBool = AtomicBool::new(false);

fn folder(data: &Path) -> PathBuf {
    data.join("pxpipe")
}

fn package(data: &Path) -> PathBuf {
    folder(data).join("node_modules").join(PACKAGE)
}

fn entry(data: &Path) -> PathBuf {
    package(data).join("dist/core/library.js")
}

/// The installed version; `None` without the package.
fn version(data: &Path) -> Option<Value> {
    let about = fs::read_to_string(package(data).join("package.json")).ok()?;
    let about: Value = serde_json::from_str(&about).ok()?;
    entry(data).is_file().then(|| about["version"].clone())
}

pub(super) fn is_installed(data: &Path) -> bool {
    version(data).is_some()
}

fn start() {
    STOPPED.store(false, Ordering::Relaxed);
    let _ = STARTED.compare_exchange(0, js_now(), Ordering::Relaxed, Ordering::Relaxed);
}

/// Answers whether it was running.
pub(super) fn stop() -> bool {
    STOPPED.store(true, Ordering::Relaxed);
    STARTED.swap(0, Ordering::Relaxed) != 0
}

pub(super) fn status(data: &Path) -> Value {
    let version = version(data);
    let started = STARTED.load(Ordering::Relaxed);
    let running = version.is_some() && started != 0;
    json!({
        "installed": version.is_some(), "installing": INSTALLING.load(Ordering::Relaxed),
        "version": version, "path": version.as_ref().map(|_| package(data)),
        "running": running, "loadedAt": running.then_some(started),
        "uptimeMs": if running { js_now() - started } else { 0 },
        "npmAvailable": programs::find("npm").is_some(), "mode": "library",
    })
}

/// Why the runner gave no result: the package does not load, or its work failed.
enum Broken {
    Load(String),
    Work(String),
}

/// One run of the package. `None` when the time was over.
fn run(
    data: &Path,
    body: &str,
    model: &Value,
    options: Value,
    limit: Duration,
) -> Result<Option<Value>, Broken> {
    let load = |message: &str| Broken::Load(message.to_owned());
    let node =
        programs::find("node").ok_or_else(|| load("node was not found; PXPIPE needs Node.js"))?;
    let entry = reqwest::Url::from_file_path(entry(data)).map_err(|()| load("bad data folder"))?;
    let request =
        json!({"entry": entry.as_str(), "body": body, "model": model, "options": options});
    let mut command = programs::command(&node);
    command.args(["--input-type=module", "--eval", RUNNER]);
    let answer = programs::output(command, Some(js::stringify(&request).into_bytes()), limit);
    let answer = answer.map_err(|error| Broken::Load(error.to_string()))?;
    let Some(answer) = answer else {
        return Ok(None);
    };
    let answer: Value = serde_json::from_str(&answer)
        .map_err(|_| Broken::Work("the package gave no answer".into()))?;
    let error = answer["error"].as_str().map(str::to_owned);
    match (answer["stage"].as_str(), error) {
        (Some("load"), Some(error)) => Err(Broken::Load(error)),
        (_, Some(error)) => Err(Broken::Work(error)),
        _ => Ok(Some(answer)),
    }
}

/// `transformAnthropicMessages` for a request of the chat; `None` when the time was over.
pub(super) fn transform(
    data: &Path,
    body: &str,
    model: &Value,
    min_chars: f64,
    limit: Duration,
) -> Result<Option<Value>, String> {
    let options = json!({"minCompressChars": js::number(min_chars)});
    match run(data, body, model, options, limit) {
        Ok(answer) => {
            start();
            Ok(answer)
        }
        Err(Broken::Load(error) | Broken::Work(error)) => Err(error),
    }
}

/// Whether the chat may use it.
pub(super) fn is_usable(data: &Path) -> bool {
    !STOPPED.load(Ordering::Relaxed) && is_installed(data)
}

/// `runHealthCheck`
pub(super) fn health(data: &Path) -> Value {
    let mut checks = Vec::new();
    let mut check = |id: &str, label: &str, ok: bool, detail: Value| {
        checks.push(json!({"id": id, "label": label, "ok": ok, "detail": detail}));
    };
    let version = version(data);
    let shown = version
        .as_ref()
        .and_then(Value::as_str)
        .map(|version| format!("v{version}"));
    check(
        "installed",
        "PXPIPE installed",
        version.is_some(),
        json!(shown),
    );
    let error = if version.is_none() {
        Some("pxpipe not installed".to_owned())
    } else {
        let model = json!("claude-fable-5");
        let ping = json!({
            "model": model, "max_tokens": 16, "messages": [{"role": "user", "content": "ping"}],
        });
        let begin = js_now();
        let result = run(data, &js::stringify(&ping), &model, Value::Null, TEST_TIME);
        let load = "Transform module loads";
        let test = "Test request transforms";
        match result {
            Err(Broken::Load(error)) => {
                check("module", load, false, json!(error));
                Some(format!("Cannot load module: {error}"))
            }
            Ok(Some(answer)) => {
                start();
                check("module", load, true, json!(shown));
                let reason = js::to_string(&answer["reason"]);
                let detail = format!("{}ms ({reason})", js_now() - begin);
                check("transform", test, true, json!(detail));
                None
            }
            failed => {
                let error = match failed {
                    Err(Broken::Work(error)) => error,
                    _ => "the package did not answer".to_owned(),
                };
                check("module", load, true, json!(shown));
                check("transform", test, false, json!(error));
                Some(format!("Self-test failed: {error}"))
            }
        }
    };
    json!({"healthy": error.is_none(), "checks": checks, "error": error})
}

/// Runs the package once, so a broken one is told at the start. `Err` is the message.
pub(super) fn load(data: &Path) -> Result<(), String> {
    let health = health(data);
    match health["error"].as_str() {
        Some(error) => Err(error.to_owned()),
        None => Ok(()),
    }
}

/// An error with the code the page knows.
pub(super) type Failure = (String, Option<&'static str>);

/// `npm install pxpipe-proxy@latest` in the data folder. Only the user starts it.
pub(super) fn install(data: &Path) -> Result<(), Failure> {
    let npm = programs::find("npm").ok_or((
        "npm not found on PATH — Node.js/npm is required to install PXPIPE".to_owned(),
        Some("NPM_NOT_FOUND"),
    ))?;
    if INSTALLING.swap(true, Ordering::AcqRel) {
        return Err(("PXPIPE is being installed already".into(), None));
    }
    let done = run_npm(data, &npm);
    INSTALLING.store(false, Ordering::Release);
    done.map_err(|error| (error, None))
}

fn run_npm(data: &Path, npm: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("npm could not be started: {error}");
    let folder = folder(data);
    let mut log = programs::log_file(&folder.join("install.log"), true).map_err(failed)?;
    let about = folder.join("package.json");
    if !about.exists() {
        let host = json!({"name": "9router-pxpipe-host", "private": true});
        fs::write(&about, js::stringify(&host)).map_err(failed)?;
    }
    let now = js::iso_string(js_now());
    writeln!(log, "\n[{now}] npm install {PACKAGE}@latest").map_err(failed)?;
    let mut command = programs::command(npm);
    let package = format!("{PACKAGE}@latest");
    command.args(["install", &package, "--no-audit", "--no-fund", "--omit=dev"]);
    command.current_dir(&folder);
    command.stdout(log.try_clone().map_err(failed)?);
    command.stderr(log);
    let mut child = command.spawn().map_err(failed)?;
    let Some(status) = programs::wait(&mut child, INSTALL_TIME) else {
        return Err("npm install timed out after 5 minutes — see install.log".into());
    };
    if !status.success() {
        let code = status.code().map_or("null".into(), |code| code.to_string());
        return Err(format!(
            "npm install exited with code {code} — see install.log"
        ));
    }
    if is_installed(data) {
        Ok(())
    } else {
        Err("install finished but package is missing — see install.log".into())
    }
}

pub(super) fn install_info(data: &Path) -> Value {
    let version = version(data);
    json!({
        "installed": version.is_some(), "path": version.as_ref().map(|_| package(data)),
        "version": version,
    })
}

pub(super) fn install_log(data: &Path) -> String {
    programs::tail(&folder(data).join("install.log"), 200)
}

/// `appendPxpipeEvent`: statistics never stop a request.
pub(super) fn append_event(data: &Path, event: &Value) {
    let folder = folder(data);
    let file = folder.join("events.jsonl");
    if fs::metadata(&file).is_ok_and(|about| about.len() > MAX_EVENTS) {
        let _ = fs::rename(&file, folder.join("events.jsonl.1"));
    }
    let mut row = json!({"ts": js_now()});
    if let (Some(row), Some(event)) = (row.as_object_mut(), event.as_object()) {
        row.extend(event.clone());
    }
    let line = format!("{}\n", js::stringify(&row));
    let written =
        programs::log_file(&file, true).and_then(|mut log| log.write_all(line.as_bytes()));
    if let Err(error) = written {
        eprintln!("[PXPIPE] {}: {error}", file.display());
    }
}

/// All events, the oldest first.
pub(super) fn events(data: &Path) -> Vec<Value> {
    let mut all = Vec::new();
    for name in ["events.jsonl.1", "events.jsonl"] {
        let text = fs::read(folder(data).join(name)).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let rows = text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok());
        all.extend(rows.filter(Value::is_object));
    }
    all.sort_by_key(|event| event["ts"].as_i64());
    all
}

#[derive(Default)]
struct Totals {
    requests: u64,
    compressed: u64,
    errors: u64,
    before: f64,
    after: f64,
    saved: f64,
    images: f64,
    time: f64,
}

impl Totals {
    fn add(&mut self, event: &Value) {
        let number = |key: &str| event[key].as_f64().unwrap_or(0.0);
        self.requests += 1;
        if event["applied"] == true {
            self.compressed += 1;
            self.before += number("tokensBeforeEst");
            self.after += number("tokensAfterEst");
            self.saved += number("tokensSavedEst");
            self.images += number("imageCount");
            self.time += number("durationMs");
        } else if event["reason"] == "transform_error" || event["reason"] == "timeout" {
            self.errors += 1;
        }
    }

    fn show(&self) -> Value {
        let share = if self.before > 0.0 {
            (self.saved / self.before * 10_000.0).round() / 100.0
        } else {
            0.0
        };
        let average = if self.compressed > 0 {
            (self.time / self.compressed as f64).round()
        } else {
            0.0
        };
        json!({
            "requests": self.requests, "compressed": self.compressed,
            "bypassed": self.requests - self.compressed - self.errors, "errors": self.errors,
            "tokensBeforeEst": js::number(self.before), "tokensAfterEst": js::number(self.after),
            "tokensSavedEst": js::number(self.saved), "savedPct": js::number(share),
            "imagesGenerated": js::number(self.images), "compressionTimeMs": js::number(self.time),
            "avgCompressionMs": js::number(average),
        })
    }
}

/// `getPxpipeStats`
pub(super) fn stats(data: &Path, limit: usize) -> Value {
    let events = events(data);
    let now = js_now();
    let (year, month, day, ..) = js::local_parts(now);
    let today = js::local_ms(year, month, day, 0, 0, 0);
    let week = now - 7 * DAY;
    let month = now - 30 * DAY;
    let sum = |keep: &dyn Fn(i64) -> bool| {
        let mut totals = Totals::default();
        let kept = events
            .iter()
            .filter(|event| keep(event["ts"].as_i64().unwrap_or(0)));
        kept.for_each(|event| totals.add(event));
        totals.show()
    };
    // The original names the days in UTC.
    let name = |time: i64| js::iso_string(time)[..10].to_owned();
    let mut days = Map::new();
    for back in (0..TIMELINE_DAYS).rev() {
        let date = name(today - back * DAY);
        let on_day = |event: &&Value| name(event["ts"].as_i64().unwrap_or(0)) == date;
        let mut totals = Totals::default();
        events
            .iter()
            .filter(on_day)
            .for_each(|event| totals.add(event));
        let row = json!({
            "date": date, "tokensSavedEst": js::number(totals.saved),
            "compressed": totals.compressed, "requests": totals.requests,
        });
        days.insert(date, row);
    }
    let recent: Vec<_> = events.iter().rev().take(limit).collect();
    json!({
        "windows": {
            "all": sum(&|_| true), "today": sum(&|time| time >= today),
            "yesterday": sum(&|time| time < today && time >= today - DAY),
            "last7d": sum(&|time| time >= week), "last30d": sum(&|time| time >= month),
        },
        "timeline": days.values().collect::<Vec<_>>(), "recent": recent,
    })
}
