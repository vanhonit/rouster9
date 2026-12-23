use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nr_auth::api_key;
use nr_db::runtime::{Production, TimerDriver};
use nr_db::services::{ApiKeyGen, Deps, PricingSource, ProcessEnv, UuidCrate};
use nr_db::{Driver, InitOptions, OsRandom, SystemClock};
use serde_json::Value;
use tokio::task::JoinHandle;

use crate::original::Original;

struct TimerState {
    next_id: AtomicU64,
    cancelled: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

pub struct TokioTimers {
    state: Arc<TimerState>,
}

impl Default for TokioTimers {
    fn default() -> Self {
        Self::new()
    }
}

impl TokioTimers {
    pub fn new() -> Self {
        Self {
            state: Arc::new(TimerState {
                next_id: AtomicU64::new(1),
                cancelled: Mutex::new(HashMap::new()),
            }),
        }
    }
}

impl TimerDriver for TokioTimers {
    fn schedule(&self, delay_ms: i64, callback: Box<dyn FnOnce() + Send + 'static>) -> u64 {
        let handle = tokio::runtime::Handle::try_current();
        let Ok(handle) = handle else {
            eprintln!("[DB] a timer was scheduled outside the tokio runtime and will not run");
            return 0;
        };
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Ok(mut timers) = self.state.cancelled.lock() {
            timers.insert(id, Arc::clone(&cancelled));
        }
        let state = Arc::clone(&self.state);
        handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms.max(0) as u64)).await;
            if let Ok(mut timers) = state.cancelled.lock() {
                timers.remove(&id);
            }
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            // SQLite is blocking work, so run the callback on Tokio's worker pool.
            let _ = tokio::task::spawn_blocking(callback).await;
        });
        id
    }

    fn cancel(&self, id: u64) {
        if let Ok(mut timers) = self.state.cancelled.lock()
            && let Some(cancelled) = timers.remove(&id)
        {
            cancelled.store(true, Ordering::Release);
        }
    }
}

struct AppKeyGen;
impl ApiKeyGen for AppKeyGen {
    fn generate_api_key_with_machine(&self, machine_id: &str) -> nr_db::Result<Value> {
        let secret = std::env::var("API_KEY_SECRET").ok();
        let secret = secret.filter(|secret| !secret.is_empty());
        let secret = secret.as_deref().unwrap_or(api_key::DEFAULT_SECRET);
        let key_id = api_key::random_key_id().map_err(nr_db::Error::plain)?;
        let key = api_key::api_key(secret, machine_id, &key_id).map_err(nr_db::Error::plain)?;
        Ok(serde_json::json!({"key": key, "keyId": key_id}))
    }
}

struct CatalogCache {
    mtime: Option<std::time::SystemTime>,
    prices: Value,
}

struct AppPricing {
    data_dir: std::path::PathBuf,
    catalog: Mutex<CatalogCache>,
}

/// `!x` and `String(x)` at the source call sites (catalogOverride.js:73-75,
/// pricingRepo.js:51-66), including the undefined marker.
fn js_truthy(value: &Value) -> bool {
    nr_jsw::truthy(value)
}

fn js_string(value: &Value) -> String {
    nr_jsw::to_string(value)
}

impl AppPricing {
    fn new(data_dir: String) -> Self {
        Self {
            data_dir: data_dir.into(),
            catalog: Mutex::new(CatalogCache {
                mtime: None,
                prices: Value::Object(serde_json::Map::new()),
            }),
        }
    }

    fn catalog_prices(&self) -> Value {
        let path = self.data_dir.join("model-catalog.json");
        let mtime = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok();
        let mut cache = self
            .catalog
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if cache.mtime == mtime {
            return cache.prices.clone();
        }
        cache.mtime = mtime;
        cache.prices = mtime
            .and_then(|_| std::fs::read_to_string(&path).ok())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.get("prices").cloned())
            .filter(js_truthy)
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        cache.prices.clone()
    }
}

impl PricingSource for AppPricing {
    fn provider_pricing(&self) -> Value {
        nr_xlate_shared::providers_pricing::get_default_pricing().unwrap_or(Value::Null)
    }

    fn resolve_pricing(&self, provider: &Value, model: &Value) -> Value {
        nr_xlate_shared::providers_pricing::get_pricing_for_model(
            js_string(provider),
            js_string(model),
        )
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
    }

    fn is_free_model(&self, model: &Value) -> bool {
        nr_xlate_shared::providers_pricing::is_free_model(model.clone())
            .ok()
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    fn catalog_pricing(&self, provider: &Value, model: &Value) -> Option<Value> {
        if !js_truthy(provider) || !js_truthy(model) {
            return None;
        }
        // catalogOverride.js:25-29 baseId: last `/` segment, lowercased, cut at the first `:`.
        let base = js_string(model)
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_lowercase()
            .split(':')
            .next()
            .unwrap_or("")
            .to_owned();
        self.catalog_prices()
            .get(format!("{}:{}", js_string(provider), base))
            .filter(|value| js_truthy(value))
            .cloned()
    }

    fn calculate_cost_from_tokens(&self, tokens: &Value, pricing: &Value) -> f64 {
        nr_xlate_shared::providers_pricing::calculate_cost_from_tokens(
            tokens.clone(),
            pricing.clone(),
        )
        .unwrap_or(0.0)
    }
}

fn start_checkpoint<F>(period: Duration, checkpoint: F) -> JoinHandle<()>
where
    F: Fn() + Send + Sync + 'static,
{
    let checkpoint = Arc::new(checkpoint);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        loop {
            interval.tick().await;
            if nr_db::runtime::exited() {
                break;
            }
            let checkpoint = Arc::clone(&checkpoint);
            let _ = tokio::task::spawn_blocking(move || checkpoint()).await;
        }
    })
}

type ExitHandler = Arc<dyn Fn(i32) + Send + Sync>;

static EXIT_HANDLER: OnceLock<Mutex<Option<ExitHandler>>> = OnceLock::new();
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn was_interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

fn mark_signal(name: &str) {
    if name == "SIGINT" {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }
}

// The process-wide state is reset only by a fresh process; signal delivery is one-shot.

fn exit_handler() -> &'static Mutex<Option<ExitHandler>> {
    EXIT_HANDLER.get_or_init(|| Mutex::new(None))
}

pub struct Database {
    driver: Arc<Driver>,
    _checkpoint: JoinHandle<()>,
}

/// The data directory of the front door: the explicit one (tests), else `DATA_DIR` (unset or
/// empty is the original's falsy default). During the port there is NO default (ADR-014): the
/// original's default is the user's real data directory, which no test run may open.
fn resolve_data_dir(explicit: Option<String>, env: Option<String>) -> Result<String, nr_db::Error> {
    match explicit.or_else(|| env.filter(|value| !value.is_empty())) {
        Some(path) => Ok(path),
        None => {
            eprintln!(
                "[DB] front door: DATA_DIR is not set; during the port no database is opened"
            );
            Err(nr_db::Error::custom(
                "ERR_DATA_DIR_UNSET",
                "DATA_DIR is not set: during the port the front door does not open the default data directory",
                Value::Null,
            ))
        }
    }
}

impl Database {
    /// Opens the database under `DATA_DIR`. During the port the front door never opens the
    /// default data directory (ADR-014, ADR-021): without `DATA_DIR` there is no database
    /// here and every database route falls back to the original. The production entry point
    /// (unit J3) decides what the default is.
    pub fn start() -> Result<Self, nr_db::Error> {
        Self::start_in(None)
    }

    pub fn start_in(data_dir: Option<String>) -> Result<Self, nr_db::Error> {
        Self::open(data_dir, None)
    }

    /// Standalone (ADR-055): the binary is relocatable, so the app version is the embedded
    /// one and no repository path is read.
    pub fn start_standalone(data_dir: String) -> Result<Self, nr_db::Error> {
        Self::open(
            Some(data_dir),
            Some(crate::startup::build_version().to_owned()),
        )
    }

    fn open(data_dir: Option<String>, app_version: Option<String>) -> Result<Self, nr_db::Error> {
        let timers: Arc<dyn TimerDriver> = Arc::new(TokioTimers::new());
        let exit = Arc::new(|code: i32| {
            if let Ok(handler) = exit_handler().lock()
                && let Some(handler) = handler.as_ref()
            {
                handler(code);
            } else {
                std::process::exit(code);
            }
        });
        let _ = nr_db::runtime::install_production(Production {
            timers,
            exit,
            random: Arc::new(nr_db::runtime::os_math_random),
        });

        let host = nr_paths::Host::current();
        let data_dir = resolve_data_dir(
            data_dir,
            std::env::var_os("DATA_DIR").map(|value| value.to_string_lossy().into_owned()),
        )?;
        let clock: Arc<dyn nr_db::Clock> = Arc::new(SystemClock);
        let options = InitOptions {
            clock: Arc::clone(&clock),
            random: Arc::new(OsRandom),
            deps: Arc::new(Deps {
                uuid: Box::new(UuidCrate),
                api_key: Box::new(AppKeyGen),
                pricing: Box::new(AppPricing::new(data_dir.clone())),
                env: Box::new(ProcessEnv),
            }),
            app_version: app_version.unwrap_or_else(nr_db::backup::get_app_version),
            utc_offset_secs: nr_db::js::local_utc_offset_secs(clock.date_now()),
            recorder: None,
        };
        // requestDetailsRepo.js:224 registers its exit hooks when the module loads, before
        // `initAdapter()` adds the adapter's own (the probe does the same before its `init` op).
        nr_db::repos::request_details_repo::ensure_shutdown_handler();
        match nr_db::init(&host, &data_dir, options) {
            Ok(driver) => {
                let driver = Arc::new(driver);
                let data_file = driver.paths().data_file.clone();
                let name = driver.get().driver_name().to_string();
                eprintln!("[DB] front door opened {data_file} (driver {name})");
                Ok(Self {
                    _checkpoint: {
                        let adapter = Arc::clone(driver.get());
                        start_checkpoint(
                            Duration::from_millis(nr_db::Adapter::CHECKPOINT_INTERVAL_MS as u64),
                            move || adapter.checkpoint(),
                        )
                    },
                    driver,
                })
            }
            Err(error) => {
                eprintln!("[DB] front door could not open the database: {error:?}");
                Err(error)
            }
        }
    }

    pub fn data_file(&self) -> String {
        self.driver.paths().data_file.clone()
    }

    /// `DbPaths.data_dir`: the directory `loadJwtSecret()` reads its file from.
    pub fn data_dir(&self) -> String {
        self.driver.paths().data_dir.clone()
    }

    pub fn driver_name(&self) -> String {
        self.driver.get().driver_name().to_string()
    }

    pub fn driver(&self) -> Arc<Driver> {
        Arc::clone(&self.driver)
    }

    pub fn call(&self, name: &str, args: &[Value]) -> Option<nr_db::Result<Value>> {
        self.driver.call(name, args)
    }

    pub fn run<F, T>(&self, f: F) -> T
    where
        F: FnOnce(nr_db::repos::Ctx<'_>) -> T,
    {
        let result = f(self.driver.ctx());
        nr_db::runtime::drain_microtasks();
        result
    }

    pub fn set_exit_handler(&self, handler: Arc<dyn Fn(i32) + Send + Sync>) {
        set_exit_handler(handler);
    }

    pub fn signal(&self, name: &str) {
        mark_signal(name);
        nr_db::runtime::emit_process(name);
    }
}

pub fn set_exit_handler(handler: Arc<dyn Fn(i32) + Send + Sync>) {
    if let Ok(mut slot) = exit_handler().lock() {
        *slot = Some(handler);
    }
}

pub fn forward_signals(db: Arc<Database>) -> JoinHandle<()> {
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            let mut term =
                match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                    Ok(signal) => signal,
                    Err(_) => return,
                };
            tokio::select! {
                Ok(()) = tokio::signal::ctrl_c() => db.signal("SIGINT"),
                Some(()) = term.recv() => db.signal("SIGTERM"),
            }
        }
        #[cfg(not(unix))]
        if tokio::signal::ctrl_c().await.is_ok() {
            db.signal("SIGINT");
        }
    })
}

pub fn before_exit(_db: &Database) {
    nr_db::runtime::emit_process("beforeExit");
}

pub fn should_wait_for_original(was_interrupt: bool) -> bool {
    was_interrupt
}

/// The one coordinated production exit (P2 shutdown race). The serve tail after the
/// graceful serve ends and the nr_db `process_exit` hooks (SIGINT/SIGTERM end there)
/// both end in `application_exit`; exactly one caller owns the full sequence — the
/// database flush, the bounded child stop — before the single `finish`
/// (`std::process::exit` in production). The old path let the loser of the child-stop
/// claim return at once and still end the process, which could kill the winner
/// mid-grace and orphan the child; here a loser joins and returns only once the
/// sequence has finished (child reaped, database flushed), and a joiner whose owner
/// never finishes inside its bound takes the same sequence with the immediate stop,
/// so every caller is bounded.
struct Coordination {
    state: Mutex<CoordState>,
    done: Condvar,
}

#[derive(Clone, Copy)]
struct CoordState {
    claimed: bool,
    finished: Option<i32>,
}

fn coordination() -> &'static Coordination {
    static COORDINATION: OnceLock<Coordination> = OnceLock::new();
    COORDINATION.get_or_init(|| Coordination {
        state: Mutex::new(CoordState {
            claimed: false,
            finished: None,
        }),
        done: Condvar::new(),
    })
}

/// Resets the process-wide coordinator between tests; production never resets it
/// (the state is one-shot, like the signal delivery itself).
#[cfg(test)]
pub(crate) fn reset_coordination() {
    *coordination()
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = CoordState {
        claimed: false,
        finished: None,
    };
}

/// How one call of [`coordinate_exit`] ended: it owned the sequence, it joined one
/// that had finished, or it took the forced fallback after its bounded join ran out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExitRole {
    Owned,
    Joined,
    Forced,
}

/// One caller's inputs to the coordinated exit. The sequence is the same for every
/// caller and for the forced fallback: flush, then the stop.
pub(crate) struct ExitCall<'a> {
    pub(crate) database: Option<&'a Database>,
    pub(crate) original: &'a Original,
    pub(crate) was_interrupt: bool,
    pub(crate) code: i32,
    pub(crate) grace: Option<Duration>,
}

/// How long a joiner waits for the owner's sequence before forcing. The owner is
/// bounded by the flush hooks and by the grace itself, so the grace plus a margin
/// covers every healthy run; the fallback exists for the pathological one.
const JOIN_MARGIN: Duration = Duration::from_secs(5);

pub(crate) fn coordinate_exit(
    call: ExitCall<'_>,
    force: impl Fn(),
    finish: impl FnOnce(i32),
) -> ExitRole {
    let join_bound = call.grace.unwrap_or_default() + JOIN_MARGIN;
    coordinate_exit_with_bound(join_bound, call, force, finish)
}

/// [`coordinate_exit`] with an explicit join bound (tests shrink it; production
/// derives it from the grace).
pub(crate) fn coordinate_exit_with_bound(
    join_bound: Duration,
    call: ExitCall<'_>,
    force: impl Fn(),
    finish: impl FnOnce(i32),
) -> ExitRole {
    let coordination = coordination();
    let owner = {
        let mut state = coordination
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.finished.is_some() {
            return ExitRole::Joined;
        }
        if state.claimed {
            false
        } else {
            state.claimed = true;
            true
        }
    };
    if owner {
        // A panicked sequence must still end in the child stop and the exit: the
        // catch forces the immediate stop, and the exit is published either way.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_sequence(&call, &force, false)
        }))
        .is_err()
        {
            eprintln!("lifecycle: the exit sequence panicked; forcing the immediate stop");
            force();
        }
        publish_and_finish(call.code, finish);
        return ExitRole::Owned;
    }
    let mut state = coordination
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let bound = Instant::now() + join_bound;
    while state.finished.is_none() {
        let Some(left) = bound.checked_duration_since(Instant::now()) else {
            break;
        };
        let (next, timeout) = coordination
            .done
            .wait_timeout(state, left)
            .unwrap_or_else(|error| error.into_inner());
        state = next;
        if timeout.timed_out() {
            break;
        }
    }
    if state.finished.is_some() {
        return ExitRole::Joined;
    }
    drop(state);
    // The owner never finished inside the bound: run the same sequence with the
    // immediate stop, then the guarded publish — if the owner finishes meanwhile,
    // its exit wins and this one is skipped.
    let _ = run_sequence(&call, &force, true);
    publish_and_finish(call.code, finish);
    ExitRole::Forced
}

/// The full sequence, identical for the owner and for the forced fallback: the
/// database flush hooks, the leave-alone window after an interrupt, then the stop —
/// the bounded one for the owner, the immediate force for the fallback and for a
/// grace-less call. True when the stop reaped the child.
fn run_sequence(call: &ExitCall<'_>, force: &impl Fn(), immediate_stop: bool) -> bool {
    // The nr_db hooks make the flush idempotent (inspected, ADR-054 P2): the
    // adapter's `graceful_close` (the last `PRAGMA wal_checkpoint(TRUNCATE)` + the
    // close) is guarded by its `closed` flag and registered `once` per event, the
    // requestDetails flush skips an empty buffer, and `emit_process` no-ops once
    // the runtime has exited — on the signal path the flush and the checkpoint
    // already ran inside the signal hooks, before `process_exit` reached this code.
    if let Some(database) = call.database {
        before_exit(database);
    }
    if !immediate_stop && should_wait_for_original(call.was_interrupt) {
        let _ = call.original.wait_for_exit(Duration::from_secs(1));
    }
    if immediate_stop {
        force();
        true
    } else {
        match call.grace {
            Some(grace) => call.original.shutdown(grace),
            None => {
                force();
                true
            }
        }
    }
}

/// Publishes the finished code and runs `finish` — exactly once per process: a
/// caller whose code was already published returns without finishing (in
/// production the first exit ends the process; in the tests the recording shows a
/// single finish).
fn publish_and_finish(code: i32, finish: impl FnOnce(i32)) {
    let coordination = coordination();
    {
        let mut state = coordination
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.finished.is_some() {
            return;
        }
        state.finished = Some(code);
        coordination.done.notify_all();
    }
    finish(code);
}

/// The coordinated exit path of the application: the nr_db exit hooks reach it and
/// the serve tail calls it directly — one sequence, one `std::process::exit`, and a
/// joiner that only ever returns after the child is reaped and the database flushed.
pub(crate) fn application_exit(
    database: Option<&Database>,
    original: &Original,
    was_interrupt: bool,
    code: i32,
    grace: Option<Duration>,
) -> ExitRole {
    coordinate_exit(
        ExitCall {
            database,
            original,
            was_interrupt,
            code,
            grace,
        },
        || original.stop(),
        |code| {
            std::process::exit(code);
        },
    )
}

/// Serializes the async tests that touch the process-wide nr_db runtime: one `Database`
/// (and its production runtime) at a time, shared with `units::nr_auth`.
#[cfg(test)]
pub(crate) fn take_turn() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn write_catalog(dir: &std::path::Path, prices: &Value) {
        let text = serde_json::json!({"models": {}, "providers": {}, "prices": prices});
        std::fs::write(dir.join("model-catalog.json"), text.to_string()).unwrap();
    }

    /// catalogOverride.js:31-50, 73-76: missing file, baseId key, mtime reload, falsy args.
    #[test]
    fn catalog_pricing_reads_the_synced_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let pricing = AppPricing::new(temp.path().to_string_lossy().into_owned());
        let provider = serde_json::json!("openai");
        let model = serde_json::json!("Vendor/GPT-X:free");
        assert_eq!(pricing.catalog_pricing(&provider, &model), None);

        write_catalog(
            temp.path(),
            &serde_json::json!({"openai:gpt-x": {"input": 1}}),
        );
        assert_eq!(
            pricing.catalog_pricing(&provider, &model),
            Some(serde_json::json!({"input": 1}))
        );

        let file = std::fs::File::options()
            .write(true)
            .open(temp.path().join("model-catalog.json"))
            .unwrap();
        write_catalog(
            temp.path(),
            &serde_json::json!({"openai:gpt-x": {"input": 2}}),
        );
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        file.set_modified(later).unwrap();
        assert_eq!(
            pricing.catalog_pricing(&provider, &model),
            Some(serde_json::json!({"input": 2}))
        );

        assert_eq!(
            pricing.catalog_pricing(&serde_json::json!(""), &model),
            None
        );
        assert_eq!(pricing.catalog_pricing(&Value::Null, &model), None);
        assert_eq!(
            pricing.catalog_pricing(&provider, &serde_json::json!("")),
            None
        );
    }

    /// pricing.js MODEL_PRICING `gpt-4o` and calculateCostFromTokens.
    #[test]
    fn static_pricing_and_cost() {
        let temp = tempfile::tempdir().unwrap();
        let pricing = AppPricing::new(temp.path().to_string_lossy().into_owned());
        let resolved =
            pricing.resolve_pricing(&serde_json::json!("openai"), &serde_json::json!("gpt-4o"));
        assert_eq!(resolved["input"], 2.5);
        assert_eq!(resolved["output"], 10);
        let tokens =
            serde_json::json!({"prompt_tokens": 1_000_000, "completion_tokens": 1_000_000});
        let expected = nr_xlate_shared::providers_pricing::calculate_cost_from_tokens(
            tokens.clone(),
            resolved.clone(),
        )
        .unwrap();
        assert!(expected > 0.0);
        assert_eq!(
            pricing.calculate_cost_from_tokens(&tokens, &resolved),
            expected
        );
        assert!(!pricing.is_free_model(&serde_json::json!("gpt-4o")));
        assert!(pricing.is_free_model(&serde_json::json!("cline-free/x")));
        assert!(pricing.provider_pricing().get("tokenrouter").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn tokio_timers_fire_in_order_and_a_cancelled_one_never_runs() {
        let timers = TokioTimers::new();
        let (sender, receiver) = mpsc::channel();
        let first_sender = sender.clone();
        timers.schedule(
            100,
            Box::new(move || {
                let _ = first_sender.send("first");
            }),
        );
        let second_sender = sender.clone();
        timers.schedule(
            10,
            Box::new(move || {
                let _ = second_sender.send("second");
            }),
        );
        let cancelled_sender = sender.clone();
        let cancelled = timers.schedule(
            50,
            Box::new(move || {
                let _ = cancelled_sender.send("cancelled");
            }),
        );
        timers.cancel(cancelled);
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(10)).await;
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(1)).ok(),
            Some("second")
        );
        tokio::time::advance(Duration::from_millis(91)).await;
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(1)).ok(),
            Some("first")
        );
        assert_eq!(receiver.recv_timeout(Duration::from_millis(50)).ok(), None);
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state must stay isolated for each async test"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn database_opens_a_data_dir_and_answers_a_repository_call() {
        let result = {
            let _turn = take_turn();
            let temp = tempfile::tempdir().unwrap();
            let database =
                Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap();
            assert!(std::path::Path::new(&database.data_file()).exists());
            let data_file = database.data_file();
            let result = tokio::task::spawn_blocking(move || database.call("getSettings", &[]))
                .await
                .unwrap();
            assert!(matches!(result, Some(Ok(_))));
            assert!(std::path::Path::new(&data_file).exists());
            nr_db::runtime::reset();
            result
        };
        assert!(matches!(result, Some(Ok(_))));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_signal_closes_the_database_and_runs_the_exit_handler() {
        let _turn = take_turn();
        let temp = tempfile::tempdir().unwrap();
        let database =
            Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap();
        let code = Arc::new(Mutex::new(None));
        let recorded = Arc::clone(&code);
        database.set_exit_handler(Arc::new(move |value| {
            if let Ok(mut slot) = recorded.lock() {
                *slot = Some(value);
            }
        }));
        database.signal("SIGINT");
        assert_eq!(*code.lock().unwrap(), Some(0));
        assert!(nr_db::runtime::exited());
        nr_db::runtime::reset();
    }

    #[test]
    fn application_exit_waits_only_after_an_interrupt() {
        assert!(!should_wait_for_original(false));
        assert!(should_wait_for_original(true));
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state must stay isolated for each async test"
    )]
    #[tokio::test(start_paused = true)]
    async fn the_checkpoint_task_ends_once_the_process_has_exited() {
        let _turn = take_turn();
        // Another test may have installed the production runtime first: its exit function must
        // not end the test process when this one exits the runtime.
        set_exit_handler(Arc::new(|_| {}));
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = Arc::clone(&count);
        let task = start_checkpoint(Duration::from_millis(10), move || {
            observed.fetch_add(1, Ordering::SeqCst);
        });
        // The interval starts when the task is first polled: let that happen at t0, as it would
        // in a running server, before the clock is moved.
        tokio::task::yield_now().await;
        for tick in 1..=3 {
            tokio::time::advance(Duration::from_millis(10)).await;
            wait_until(|| count.load(Ordering::SeqCst) >= tick).await;
        }
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert!(!task.is_finished());
        nr_db::runtime::process_exit(0);
        tokio::time::advance(Duration::from_millis(10)).await;
        wait_until(|| task.is_finished()).await;
        assert!(
            task.is_finished(),
            "the checkpoint task must end once the process has exited"
        );
        task.await.unwrap();
        nr_db::runtime::reset();
    }

    #[test]
    fn the_default_data_directory_is_never_opened_during_the_port() {
        let unset = resolve_data_dir(None, None);
        assert!(
            matches!(
                unset,
                Err(nr_db::Error::Custom(ref error))
                    if error.code.as_deref() == Some("ERR_DATA_DIR_UNSET")
            ),
            "without DATA_DIR there is no database"
        );
        // An empty value is the original's falsy default: refused the same way.
        assert!(resolve_data_dir(None, Some(String::new())).is_err());
        assert_eq!(
            resolve_data_dir(None, Some("/tmp/sandbox".to_owned())).as_deref(),
            Ok("/tmp/sandbox")
        );
        assert_eq!(
            resolve_data_dir(Some("/explicit".to_owned()), None).as_deref(),
            Ok("/explicit")
        );
    }

    /// Polls `condition`: the checkpoint runs on the blocking pool, which paused time neither
    /// schedules nor waits for.
    async fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(
                std::time::Instant::now() < deadline,
                "the blocking pool did not run the checkpoint in time"
            );
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
