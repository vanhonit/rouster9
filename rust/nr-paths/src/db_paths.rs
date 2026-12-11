//! `src/lib/db/paths.js`: where the SQLite database, its backups and the legacy JSON files live.

use std::fs;
use std::io;
use std::path::Path;

use crate::host::Host;

/// paths.js:8-13 `LEGACY_FILES`, fields in the original's key order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyFiles {
    pub main: String,
    pub usage: String,
    pub disabled: String,
    pub details: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbPaths {
    pub data_dir: String,
    /// paths.js:5
    pub db_dir: String,
    /// paths.js:6
    pub data_file: String,
    /// paths.js:7
    pub backups_dir: String,
    pub legacy_files: LegacyFiles,
}

impl DbPaths {
    pub fn new(host: &Host, data_dir: &str) -> Self {
        let db_dir = host.join(&[data_dir, "db"]);
        Self {
            data_file: host.join(&[&db_dir, "data.sqlite"]),
            backups_dir: host.join(&[&db_dir, "backups"]),
            legacy_files: LegacyFiles {
                main: host.join(&[data_dir, "db.json"]),
                usage: host.join(&[data_dir, "usage.json"]),
                disabled: host.join(&[data_dir, "disabledModels.json"]),
                details: host.join(&[data_dir, "request-details.json"]),
            },
            data_dir: data_dir.into(),
            db_dir,
        }
    }

    /// paths.js:14-18 `ensureDirs()`: `existsSync` then `mkdirSync(dir, { recursive: true })`
    /// for each directory in order; the first mkdir error is thrown.
    pub fn ensure_dirs(&self) -> io::Result<()> {
        for dir in [&self.data_dir, &self.db_dir, &self.backups_dir] {
            // existsSync is false on any stat error, as Path::exists is.
            if !Path::new(dir).exists() {
                fs::create_dir_all(dir)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // node -p 'const p=require("path").posix, d="./rel/../data", db=p.join(d,"db");
    //   JSON.stringify([db, p.join(db,"data.sqlite"), p.join(d,"db.json")])'
    #[test]
    fn derived_paths_are_normalized_but_data_dir_is_not() {
        let host = Host::fixed("darwin", "arm64", &[], None);
        let paths = DbPaths::new(&host, "./rel/../data");
        assert_eq!(paths.data_dir, "./rel/../data");
        assert_eq!(paths.db_dir, "data/db");
        assert_eq!(paths.data_file, "data/db/data.sqlite");
        assert_eq!(paths.legacy_files.main, "data/db.json");
    }
}
