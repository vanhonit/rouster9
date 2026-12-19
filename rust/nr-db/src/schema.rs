//! `src/lib/db/schema.js`: the declarative schema and the PRAGMAs the adapter applies.

/// schema.js:6
pub const SCHEMA_VERSION: i64 = 2;

/// schema.js:8-16, byte for byte.
pub const PRAGMA_SQL: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
PRAGMA mmap_size = 30000000;
PRAGMA cache_size = -64000;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
";

/// One column: its name and its definition, in declaration order.
pub type Column = (&'static str, &'static str);

pub struct TableDef {
    pub columns: &'static [Column],
    /// Appended after the columns when present (`kv`).
    pub primary_key: Option<&'static str>,
    pub indexes: &'static [&'static str],
}

const fn table(columns: &'static [Column], indexes: &'static [&'static str]) -> TableDef {
    TableDef {
        columns,
        primary_key: None,
        indexes,
    }
}

/// schema.js:19-158 `TABLES`, tables in declaration order.
/// The `_meta` table on its own: `runVersionedMigrations` bootstraps it before the others.
const META_TABLE: TableDef = table(
    &[("key", "TEXT PRIMARY KEY"), ("value", "TEXT NOT NULL")],
    &[],
);

pub const TABLES: &[(&str, TableDef)] = &[
    ("_meta", META_TABLE),
    (
        "settings",
        table(
            &[
                ("id", "INTEGER PRIMARY KEY CHECK (id = 1)"),
                ("data", "TEXT NOT NULL"),
            ],
            &[],
        ),
    ),
    (
        "providerConnections",
        table(
            &[
                ("id", "TEXT PRIMARY KEY"),
                ("provider", "TEXT NOT NULL"),
                ("authType", "TEXT NOT NULL"),
                ("name", "TEXT"),
                ("email", "TEXT"),
                ("priority", "INTEGER"),
                ("isActive", "INTEGER DEFAULT 1"),
                ("data", "TEXT NOT NULL"),
                ("createdAt", "TEXT NOT NULL"),
                ("updatedAt", "TEXT NOT NULL"),
            ],
            &[
                "CREATE INDEX IF NOT EXISTS idx_pc_provider ON providerConnections(provider)",
                "CREATE INDEX IF NOT EXISTS idx_pc_provider_active ON providerConnections(provider, isActive)",
                "CREATE INDEX IF NOT EXISTS idx_pc_priority ON providerConnections(provider, priority)",
            ],
        ),
    ),
    (
        "providerNodes",
        table(
            &[
                ("id", "TEXT PRIMARY KEY"),
                ("type", "TEXT"),
                ("name", "TEXT"),
                ("data", "TEXT NOT NULL"),
                ("createdAt", "TEXT NOT NULL"),
                ("updatedAt", "TEXT NOT NULL"),
            ],
            &["CREATE INDEX IF NOT EXISTS idx_pn_type ON providerNodes(type)"],
        ),
    ),
    (
        "proxyPools",
        table(
            &[
                ("id", "TEXT PRIMARY KEY"),
                ("isActive", "INTEGER DEFAULT 1"),
                ("testStatus", "TEXT"),
                ("data", "TEXT NOT NULL"),
                ("createdAt", "TEXT NOT NULL"),
                ("updatedAt", "TEXT NOT NULL"),
            ],
            &[
                "CREATE INDEX IF NOT EXISTS idx_pp_active ON proxyPools(isActive)",
                "CREATE INDEX IF NOT EXISTS idx_pp_status ON proxyPools(testStatus)",
            ],
        ),
    ),
    (
        "apiKeys",
        table(
            &[
                ("id", "TEXT PRIMARY KEY"),
                ("key", "TEXT UNIQUE NOT NULL"),
                ("name", "TEXT"),
                ("machineId", "TEXT"),
                ("isActive", "INTEGER DEFAULT 1"),
                ("createdAt", "TEXT NOT NULL"),
                ("accessRestricted", "INTEGER DEFAULT 0"),
                ("accessAllow", "TEXT"),
                // schema.js apiKeys (7dc92335 note; 8c6fb55a per-key limit + expiry, null = none).
                ("note", "TEXT"),
                ("limitType", "TEXT"),
                ("limitValue", "REAL"),
                ("limitReset", "TEXT"),
                ("expiresAt", "TEXT"),
            ],
            &["CREATE INDEX IF NOT EXISTS idx_ak_key ON apiKeys(key)"],
        ),
    ),
    (
        "combos",
        table(
            &[
                ("id", "TEXT PRIMARY KEY"),
                ("name", "TEXT UNIQUE NOT NULL"),
                ("kind", "TEXT"),
                ("models", "TEXT NOT NULL"),
                ("createdAt", "TEXT NOT NULL"),
                ("updatedAt", "TEXT NOT NULL"),
            ],
            &["CREATE INDEX IF NOT EXISTS idx_combo_name ON combos(name)"],
        ),
    ),
    (
        "kv",
        TableDef {
            columns: &[
                ("scope", "TEXT NOT NULL"),
                ("key", "TEXT NOT NULL"),
                ("value", "TEXT NOT NULL"),
            ],
            primary_key: Some("PRIMARY KEY (scope, key)"),
            indexes: &["CREATE INDEX IF NOT EXISTS idx_kv_scope ON kv(scope)"],
        },
    ),
    (
        "usageHistory",
        table(
            &[
                ("id", "INTEGER PRIMARY KEY AUTOINCREMENT"),
                ("timestamp", "TEXT NOT NULL"),
                ("provider", "TEXT"),
                ("model", "TEXT"),
                ("connectionId", "TEXT"),
                ("apiKey", "TEXT"),
                ("endpoint", "TEXT"),
                ("promptTokens", "INTEGER DEFAULT 0"),
                ("completionTokens", "INTEGER DEFAULT 0"),
                ("cost", "REAL DEFAULT 0"),
                ("status", "TEXT"),
                ("tokens", "TEXT"),
                ("meta", "TEXT"),
            ],
            &[
                "CREATE INDEX IF NOT EXISTS idx_uh_ts ON usageHistory(timestamp DESC)",
                "CREATE INDEX IF NOT EXISTS idx_uh_provider ON usageHistory(provider)",
                "CREATE INDEX IF NOT EXISTS idx_uh_model ON usageHistory(model)",
                "CREATE INDEX IF NOT EXISTS idx_uh_conn ON usageHistory(connectionId)",
                // schema.js usageHistory (8c6fb55a): per-key period usage reads by (apiKey, timestamp).
                "CREATE INDEX IF NOT EXISTS idx_uh_key_ts ON usageHistory(apiKey, timestamp)",
            ],
        ),
    ),
    (
        "usageDaily",
        table(
            &[("dateKey", "TEXT PRIMARY KEY"), ("data", "TEXT NOT NULL")],
            &[],
        ),
    ),
    (
        "requestDetails",
        table(
            &[
                ("id", "TEXT PRIMARY KEY"),
                ("timestamp", "TEXT NOT NULL"),
                ("provider", "TEXT"),
                ("model", "TEXT"),
                ("connectionId", "TEXT"),
                ("status", "TEXT"),
                ("data", "TEXT NOT NULL"),
            ],
            &[
                "CREATE INDEX IF NOT EXISTS idx_rd_ts ON requestDetails(timestamp DESC)",
                "CREATE INDEX IF NOT EXISTS idx_rd_provider ON requestDetails(provider)",
                "CREATE INDEX IF NOT EXISTS idx_rd_model ON requestDetails(model)",
                "CREATE INDEX IF NOT EXISTS idx_rd_conn ON requestDetails(connectionId)",
            ],
        ),
    ),
];

/// schema.js:160-165 `buildCreateTableSql`.
pub fn build_create_table_sql(name: &str, def: &TableDef) -> String {
    let mut parts: Vec<String> = def
        .columns
        .iter()
        .map(|(k, v)| format!("{k} {v}"))
        .collect();
    if let Some(pk) = def.primary_key {
        parts.push(pk.to_string());
    }
    format!("CREATE TABLE IF NOT EXISTS {name} ({})", parts.join(", "))
}

/// The `_meta` table definition, for callers that bootstrap it like `runVersionedMigrations`.
pub fn meta_table_def() -> &'static TableDef {
    &META_TABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    // node --input-type=module -e 'import {TABLES,buildCreateTableSql} from "./src/lib/db/schema.js";
    //   for (const [n,d] of Object.entries(TABLES)) if (n==="kv"||n==="_meta") console.log(buildCreateTableSql(n,d))'
    #[test]
    fn create_table_sql_matches_node() {
        let kv = &TABLES.iter().find(|(n, _)| *n == "kv").unwrap().1;
        assert_eq!(
            build_create_table_sql("kv", kv),
            "CREATE TABLE IF NOT EXISTS kv (scope TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (scope, key))"
        );
        let meta = &TABLES.iter().find(|(n, _)| *n == "_meta").unwrap().1;
        assert_eq!(
            build_create_table_sql("_meta", meta),
            "CREATE TABLE IF NOT EXISTS _meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)"
        );
    }
}
