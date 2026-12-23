//! `GET /api/usage/stream`: live usage for the dashboard (src/app/api/usage/stream/route.js).
//! Standalone only, behind the dashboard login. Proof: rust/testkit/live-usage-check.mjs.
//!
//! The usage repository tells of a change; this side reads the numbers again. A slow page never
//! builds up a queue: changes that arrive while it is busy become one new read. The stream ends
//! when the server stops, or an open page would hold the stop up.
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use nr_db::js;
use serde_json::Value;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::db::Database;
use crate::original::{self, Original};

const PING: Duration = Duration::from_secs(25);

/// Every change of the usage repository, for all open streams.
static CHANGES: LazyLock<broadcast::Sender<&'static str>> = LazyLock::new(|| {
    let sender = broadcast::channel(64).0;
    let forward = sender.clone();
    nr_db::repos::usage_repo::on_stats_event(Box::new(move |event| {
        // An error only means that no page is open.
        let _ = forward.send(event);
    }));
    sender
});

struct Live {
    database: Arc<Database>,
    changes: broadcast::Receiver<&'static str>,
    stats: Option<Value>,
    ready: VecDeque<String>,
}

impl Live {
    async fn call(&self, name: &'static str) -> Option<Value> {
        let database = Arc::clone(&self.database);
        let task = tokio::task::spawn_blocking(move || database.call(name, &[]));
        match task.await.ok()?? {
            Ok(value) => Some(value),
            Err(error) => {
                eprintln!("[API] {name}: {error}");
                None
            }
        }
    }

    async fn activity(&mut self) -> Option<()> {
        let active = self.call("activeProviders").await?;
        let active = js::stringify(&active);
        self.ready
            .push_back(format!("event: activity\ndata: {active}\n\n"));
        Some(())
    }

    /// The last totals with the requests that run now.
    async fn quick(&mut self) -> Option<()> {
        let Some(mut stats) = self.stats.clone() else {
            return Some(());
        };
        let now = self.call("getActiveRequests").await?;
        for name in ["activeRequests", "recentRequests", "errorProvider"] {
            js::set(&mut stats, name, now[name].clone());
        }
        self.ready
            .push_back(format!("data: {}\n\n", js::stringify(&stats)));
        Some(())
    }

    async fn full(&mut self) -> Option<()> {
        let stats = self.call("getUsageStats").await?;
        self.ready
            .push_back(format!("data: {}\n\n", js::stringify(&stats)));
        self.stats = Some(stats);
        Some(())
    }

    /// Waits for a change and prepares its events; `None` ends the stream.
    async fn wait(&mut self) -> Option<()> {
        let change = tokio::time::timeout(PING, self.changes.recv()).await;
        let mut seen = match change {
            Err(_) => {
                self.ready.push_back(": ping\n\n".into());
                return Some(());
            }
            Ok(Err(RecvError::Closed)) => return None,
            Ok(Err(RecvError::Lagged(_))) => vec!["activity", "update"],
            Ok(Ok(event)) => vec![event],
        };
        loop {
            match self.changes.try_recv() {
                Ok(event) => seen.push(event),
                Err(broadcast::error::TryRecvError::Lagged(_)) => seen.push("update"),
                Err(_) => break,
            }
        }
        if seen.contains(&"activity") {
            self.activity().await?;
        }
        if seen.contains(&"update") {
            self.quick().await?;
            self.full().await?;
        } else if seen.contains(&"pending") {
            self.quick().await?;
        }
        Some(())
    }
}

pub async fn handle(req: Request) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    if let Some(original) = original.filter(|original| !original.is_standalone()) {
        return original::proxy(State(original), req).await;
    }
    let database = req.extensions().get::<Option<Arc<Database>>>();
    let Some(database) = database.cloned().flatten() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Listening starts before the first read, so no change is lost between them.
    let changes = CHANGES.subscribe();
    let mut live = Live {
        database,
        changes,
        stats: None,
        ready: VecDeque::new(),
    };
    if live.activity().await.is_none() || live.full().await.is_none() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let stop = Box::pin(original::shutdown_signal());
    let events = futures_util::stream::unfold((live, stop), |(mut live, mut stop)| async move {
        while live.ready.is_empty() {
            tokio::select! {
                next = live.wait() => next?,
                () = &mut stop => return None,
            }
        }
        let event = Bytes::from(live.ready.pop_front()?);
        Some((Ok::<_, Infallible>(event), (live, stop)))
    });
    let headers = [
        (header::CONTENT_TYPE, "text/event-stream"),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    (headers, Body::from_stream(events)).into_response()
}
