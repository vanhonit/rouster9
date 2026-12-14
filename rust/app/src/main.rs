#![expect(
    unused_imports,
    reason = "the generated units/mod.rs imports `options` without calling it"
)]

pub mod db;
mod original;
mod peer;
mod units;

use std::net::SocketAddr;

use axum::Extension;
use axum::middleware;
use axum::serve::ListenerExt;
use original::shutdown_signal;

#[tokio::main]
async fn main() {
    original::report_fallbacks();
    let database = db::Database::start().ok().map(std::sync::Arc::new);
    let original = original::Original::start().await;
    if let Some(database) = database.as_ref() {
        let child = original.clone();
        database.set_exit_handler(std::sync::Arc::new(move |code| {
            db::application_exit(&child, db::was_interrupted(), code);
        }));
        let _signals = db::forward_signals(std::sync::Arc::clone(database));
    }
    let app = units::router()
        .with_state(original.clone())
        .layer(middleware::from_fn_with_state((), peer::normalize_request))
        .layer(Extension(database.clone()))
        .layer(Extension(original.clone()));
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
    if let Some(database) = database.as_ref() {
        db::before_exit(database);
    }
    original.stop();
}
