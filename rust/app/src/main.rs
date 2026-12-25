#![expect(
    unused_imports,
    reason = "the generated units/mod.rs imports `options` without calling it"
)]

/// Printed lines are kept for the dashboard's console page as well (`nr_jsw::console`).
macro_rules! println {
    ($($text:tt)*) => { nr_jsw::console::out(&format!($($text)*)) };
}
macro_rules! eprintln {
    ($($text:tt)*) => { nr_jsw::console::err(&format!($($text)*)) };
}

mod dashboard;
pub mod db;
mod guard_inputs;
mod original;
mod outbound;
mod peer;
mod remote_image;
mod standalone;
mod startup;
mod units;

use std::net::SocketAddr;

use axum::Extension;
use axum::middleware;
use axum::serve::ListenerExt;
use original::shutdown_signal;
use startup::{Mode, ProductionConfig, StandaloneConfig};

#[tokio::main]
async fn main() {
    match startup::detect(env_lookup) {
        Mode::Test => sandbox().await,
        Mode::Production(config) => production(config).await,
        Mode::Standalone(config) => standalone(config).await,
        Mode::Refused(refusal) => {
            // No implicit default: without an explicit mode nothing starts (ADR-054). The
            // messages name the configuration fields, never a value.
            for message in refusal.messages() {
                eprintln!("startup refused: {message}");
            }
            std::process::exit(2);
        }
    }
}

/// Reads one variable of the process environment for the startup parser. Only ever read,
/// never written: the process is multithreaded once the runtime starts, and the child gets
/// its environment through `std::process::Command`, which mutates nothing here.
fn env_lookup(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The test launcher (`FRONT_DOOR_SHARED_SANDBOX=1`): the replay/record harness, the
/// behaviour `main` has always had, unchanged (ADR-014: sandbox data only). Before anything
/// opens, the sandbox itself is proven: `HOME` and `DATA_DIR` must be existing directories
/// under the testkit scratch the launcher creates them in — canonicalized, so a symlink or
/// `..` cannot lead at the operator's real home or database.
async fn sandbox() {
    let scratch = std::path::Path::new(original::ROOT).join(startup::SANDBOX_SCRATCH);
    if let Err(refusal) = startup::validate_sandbox(&|name| std::env::var_os(name), &scratch) {
        for message in refusal.messages() {
            eprintln!("sandbox refused: {message}");
        }
        std::process::exit(2);
    }
    original::report_fallbacks();
    let database = db::Database::start().ok().map(std::sync::Arc::new);
    let original = original::Original::start().await;
    let port = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    // During the port the front door is a test harness in front of the original running on
    // test data without an API key, so it listens on loopback only unless `HOST` says else.
    let host: std::net::IpAddr = std::env::var("HOST")
        .ok()
        .and_then(|h| h.parse().ok())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(host, port))
        .await
        .expect("binding the port");
    serve(database, original, listener, None).await;
}

/// Production (`NROUTER_RUN_MODE=production`, ADR-054): the validated configuration only,
/// a fatal database, the public socket bound before the child exists, then the real Next
/// standalone server on a private loopback port. Never the test launcher, never a replay
/// journal, no mock infrastructure.
async fn production(config: ProductionConfig) {
    // Bound before the child exists, so a bind failure cannot leave a stray child behind.
    let listener =
        match tokio::net::TcpListener::bind(SocketAddr::new(config.host, config.port)).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!(
                    "production startup failed: binding {}:{}: {error}",
                    config.host, config.port
                );
                std::process::exit(1);
            }
        };
    // Every configuration check passed before this opens; production never runs without its
    // persistent database, so a failure here is fatal (the sandbox keeps its behaviour). The
    // error is printed with its `Display`, never its `Debug`: `Debug` carries the whole
    // structure (connection details, resolved paths), `Display` only the failure message.
    let data_dir = config.data_dir.to_string_lossy().into_owned();
    let database = match db::Database::start_in(Some(data_dir)) {
        Ok(database) => std::sync::Arc::new(database),
        Err(error) => {
            eprintln!("production startup failed: the database did not open: {error}");
            std::process::exit(1);
        }
    };
    let original = original::Original::start_standalone(&config.standalone_dir).await;
    let grace = Some(original::CHILD_GRACE);
    // Crash containment (P2): from readiness on, an unexpected child death is fatal. The
    // watcher's report ends in the same coordinated exit as every other caller — the
    // database flush, the (already reaped) child confirmed, then the single nonzero
    // exit — so it cannot race a simultaneous signal path into a raw `process::exit`
    // while that path is still stopping the child. On the narrow window where a signal
    // claimed the exit first, the report still prints and the sequence runs once under
    // the owner (the crash code loses the coin flip to the signal's code; the child is
    // reaped either way). The report names the child's status, never configuration or
    // secrets.
    let crash_database = std::sync::Arc::clone(&database);
    let crash_original = original.clone();
    let _crash_watcher = original.watch_for_unexpected_exit(original::CRASH_POLL, move |message| {
        eprintln!("production fatal: {message}; the front door stops");
        db::application_exit(
            Some(&crash_database),
            &crash_original,
            db::was_interrupted(),
            1,
            grace,
        );
    });
    serve(Some(database), original, listener, grace).await;
}

/// Standalone (`NROUTER_RUN_MODE=standalone`, ADR-055): this process alone. No child is
/// spawned and there is no crash watcher; what is not ported answers 501. The exit is the
/// coordinated one of the other modes, so the database is flushed by one owner.
async fn standalone(config: StandaloneConfig) {
    let listener =
        match tokio::net::TcpListener::bind(SocketAddr::new(config.host, config.port)).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!(
                    "standalone startup failed: binding {}:{}: {error}",
                    config.host, config.port
                );
                std::process::exit(1);
            }
        };
    let data_dir = config.data_dir.to_string_lossy().into_owned();
    let database = match db::Database::start_standalone(data_dir) {
        Ok(database) => std::sync::Arc::new(database),
        Err(error) => {
            eprintln!("standalone startup failed: the database did not open: {error}");
            std::process::exit(1);
        }
    };
    match database.call("getSettings", &[]) {
        Some(Ok(settings)) => outbound::apply(&settings),
        _ => outbound::block(),
    }
    units::nr_models_extra::nr_catalog_sync::start(&database);
    let original = original::Original::standalone();
    // The grace has no child to wait for; it holds the signal handlers for the serve lifetime.
    let grace = Some(original::CHILD_GRACE);
    serve(Some(database), original, listener, grace).await;
}

/// The router with its layers. axum runs the layer added LAST first, so the standalone guard
/// is added before the peer and extension layers: it then sees the verified `PeerContext`,
/// the database and the original. Outside standalone Node owns the guard.
pub(crate) fn app(
    database: Option<std::sync::Arc<db::Database>>,
    original: original::Original,
) -> axum::Router {
    let standalone = original.is_standalone();
    let app = units::router().with_state(original.clone());
    let app = if standalone {
        app.layer(middleware::from_fn(standalone::guard_request))
    } else {
        app
    };
    app.layer(middleware::from_fn_with_state((), peer::normalize_request))
        .layer(Extension(database))
        .layer(Extension(original))
}

/// The router and the serve/shutdown tail shared by all modes. The caller binds `listener`,
/// so production's socket is held before the child starts. `grace` is `None` in the sandbox
/// (the immediate kill, unchanged) and `Some(CHILD_GRACE)` in production: the exit paths
/// stop the child with SIGTERM and only force the reap after the grace (`P2`, bounded).
async fn serve(
    database: Option<std::sync::Arc<db::Database>>,
    original: original::Original,
    listener: tokio::net::TcpListener,
    grace: Option<std::time::Duration>,
) {
    if let Some(database) = database.as_ref() {
        let child = original.clone();
        let exit_database = std::sync::Arc::clone(database);
        database.set_exit_handler(std::sync::Arc::new(move |code| {
            // The nr_db signal hooks end here (SIGINT/SIGTERM reach `process_exit` after
            // their flush handlers ran): same coordinated exit as the serve tail below —
            // one owner runs the sequence once, the other joins, neither exits raw.
            db::application_exit(
                Some(&exit_database),
                &child,
                db::was_interrupted(),
                code,
                grace,
            );
        }));
        let _signals = db::forward_signals(std::sync::Arc::clone(database));
    }
    // Production only: hold SIGINT/SIGTERM handlers for the whole serve lifetime, so a
    // second signal while a stop is in flight cannot fall through to the default
    // disposition and kill the process before the bounded child stop has run — a mid-stop
    // default kill would orphan exactly the child the forced reap is about to clean up.
    // The first signal's own receivers drop as the shutdown paths complete; these cover
    // the window until the process is gone. The sandbox keeps its behaviour.
    #[cfg(unix)]
    let _lifetime_signal_guards = if grace.is_some() {
        Some((
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok(),
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok(),
        ))
    } else {
        None
    };
    #[cfg(not(unix))]
    let _lifetime_signal_guards = ();
    let app = app(database.clone(), original.clone());
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let serving = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal());
    tokio::select! {
        served = std::future::IntoFuture::into_future(serving) => served.expect("serving"),
        () = async {
            shutdown_signal().await;
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        } => {}
    }
    // One coordinated exit for every caller (the P2 shutdown race): the serve tail and
    // the nr_db exit hooks both end in `db::application_exit`; exactly one of them owns
    // the sequence — the flush hooks (idempotent: on the signal path they already ran
    // inside the signal handlers), then the bounded stop — and the single process exit.
    // The other joins and returns only once the child is reaped and the database is
    // flushed, so neither caller can end the process while the child is still alive.
    let _ = db::application_exit(
        database.as_deref(),
        &original,
        db::was_interrupted(),
        0,
        grace,
    );
}
