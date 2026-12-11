//! `src/lib/db/driver.js`: open the database once per process, run the migration once.
//!
//! The original picks a driver per runtime (`bun:sqlite` → `better-sqlite3` → `node:sqlite` →
//! `sql.js`) and holds the adapter in a module-level singleton behind `getAdapter()`. Here the
//! engine is SQLx (ADR-012/ADR-013), the adapter is created once by [`init`] and shared
//! ([`Driver::get`]); a second call to [`init`] is the caller's decision, not guarded here.

use std::sync::Arc;

use nr_paths::{DbPaths, Host};

use crate::Recorder;
use crate::adapter::{Adapter, RandomSource, open};
use crate::clock::Clock;
use crate::error::Result;
use crate::migrate::{MigratePaths, run_migration_once};
use crate::repos::{Ctx, call};
use crate::services::Deps;

/// Everything the database layer takes from its surroundings at start-up.
pub struct InitOptions {
    /// `Date.now()` / `new Date()`: the app's clock, or a deterministic one in tests.
    pub clock: Arc<dyn Clock>,
    /// `Math.random()` (savepoint names) and `crypto.randomBytes()`.
    pub random: Arc<dyn RandomSource>,
    /// The services of the units that are not part of this crate (UUID, API key, pricing, env).
    pub deps: Arc<Deps>,
    /// `getAppVersion()`: the application version `migrate.js` records in `_meta`.
    pub app_version: String,
    /// The local zone's offset from UTC in seconds, for the backup folder's timestamp.
    pub utc_offset_secs: i64,
    /// Receives every adapter call (`run` / `get` / `all` / `exec`). The app installs none;
    /// the differential harness records them.
    pub recorder: Option<Box<dyn Recorder>>,
}

pub struct Driver {
    adapter: Arc<Adapter>,
    clock: Arc<dyn Clock>,
    deps: Arc<Deps>,
    paths: DbPaths,
    migrate_paths: MigratePaths,
}

impl Driver {
    /// The shared adapter (`getAdapterSync()`).
    pub fn get(&self) -> &Arc<Adapter> {
        &self.adapter
    }

    pub fn paths(&self) -> &DbPaths {
        &self.paths
    }

    pub fn migrate_paths(&self) -> &MigratePaths {
        &self.migrate_paths
    }

    /// The context the repository functions take.
    pub fn ctx(&self) -> Ctx<'_> {
        Ctx {
            adapter: self.adapter.clone(),
            clock: self.clock.clone(),
            deps: self.deps.clone(),
            paths: &self.paths,
            migrate_paths: &self.migrate_paths,
        }
    }

    /// Call a repository function by name (the differential harness' op list).
    pub fn call(
        &self,
        name: &str,
        args: &[serde_json::Value],
    ) -> Option<Result<serde_json::Value>> {
        let result = call(&self.ctx(), name, args);
        if crate::runtime::production_installed_for_driver() {
            crate::runtime::drain_microtasks();
        }
        result
    }
}

/// driver.js:81-99 `initAdapter()`: `ensureDirs()`, open, log, `runMigrationOnce(adapter)`.
pub fn init(host: &Host, data_dir: &str, options: InitOptions) -> Result<Driver> {
    let InitOptions {
        clock,
        random,
        deps,
        app_version,
        utc_offset_secs,
        recorder,
    } = options;
    let paths = DbPaths::new(host, data_dir);
    paths.ensure_dirs()?;
    let migrate_paths = MigratePaths::new(host, data_dir);
    let adapter = Arc::new(open(&paths.data_file, random, recorder)?);
    tracing::info!(
        "{}",
        format!(
            "[DB] Driver: {} | file: {}",
            adapter.driver_name(),
            paths.data_file
        )
    );
    run_migration_once(
        &adapter,
        &migrate_paths,
        &app_version,
        clock.as_ref(),
        utc_offset_secs,
    )?;
    // nodeSqliteAdapter.js:46-49: the adapter owns beforeExit / SIGINT / SIGTERM (registered
    // here, at `initAdapter()`, after the modules that loaded earlier); a signal closes the
    // database and exits the process at once. The original's 60 s WAL checkpoint interval is a
    // concern of the production wiring: the probe runtime has no real intervals.
    {
        let before_exit = Arc::clone(&adapter);
        crate::runtime::process_once("beforeExit", move || before_exit.graceful_close());
        for signal in ["SIGINT", "SIGTERM"] {
            let adapter = Arc::clone(&adapter);
            crate::runtime::process_once(signal, move || {
                adapter.graceful_close();
                crate::runtime::process_exit(0);
            });
        }
    }
    // (app_version is owned here; run_migration_once borrows it.)
    Ok(Driver {
        adapter,
        clock,
        deps,
        paths,
        migrate_paths,
    })
}
