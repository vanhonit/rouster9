//! The repositories of `src/lib/db/repos/`, ported statement by statement. One module per file.
//!
//! Every exported function of the original is a free function taking the [`Ctx`]: the shared
//! adapter, the clock, the injected services and the paths. Each module also has `call`, the
//! name-based entry the differential harness uses (`call` returns `None` for a name it does not
//! know).

use std::sync::Arc;

use serde_json::Value;

use crate::adapter::Adapter;
use crate::clock::Clock;
use crate::error::Result;
use crate::migrate::MigratePaths;
use crate::services::Deps;

pub mod alias_repo;
pub mod api_keys_repo;
pub mod combos_repo;
pub mod connections_repo;
pub mod disabled_models_repo;
pub mod index_repo;
pub mod key_access;
pub mod key_limits;
pub mod nodes_repo;
pub mod pricing_repo;
pub mod proxy_pools_repo;
pub mod request_details_repo;
pub mod settings_repo;
pub mod usage_repo;
pub mod usage_stats;

/// What a repository function runs with: `getAdapter()`, `Date.now()`, `uuidv4()`, the dynamic
/// imports and the paths, all explicit instead of module state.
pub struct Ctx<'a> {
    pub adapter: Arc<Adapter>,
    pub clock: Arc<dyn Clock>,
    pub deps: Arc<Deps>,
    pub paths: &'a nr_paths::DbPaths,
    pub migrate_paths: &'a MigratePaths,
}

/// Call a repository function by its original name; `None` when no module knows it.
pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    settings_repo::call(ctx, name, args)
        .or_else(|| connections_repo::call(ctx, name, args))
        .or_else(|| nodes_repo::call(ctx, name, args))
        .or_else(|| proxy_pools_repo::call(ctx, name, args))
        .or_else(|| api_keys_repo::call(ctx, name, args))
        .or_else(|| combos_repo::call(ctx, name, args))
        .or_else(|| alias_repo::call(ctx, name, args))
        .or_else(|| disabled_models_repo::call(ctx, name, args))
        .or_else(|| pricing_repo::call(ctx, name, args))
        .or_else(|| index_repo::call(ctx, name, args))
        .or_else(|| usage_stats::call(ctx, name, args))
        .or_else(|| request_details_repo::call(ctx, name, args))
        .or_else(|| usage_repo::call(ctx, name, args))
}
