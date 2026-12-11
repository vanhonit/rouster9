//! `src/lib/db/backup.js` + `version.js`: the safety backups taken before a schema change.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::adapter::Adapter;
use crate::error::Result;

/// backup.js:13
pub const KEEP_BACKUPS: usize = 3;
/// backup.js:16: tables excluded from safety backups (large, non-critical, reproducible).
pub const BACKUP_EXCLUDE_TABLES: &[&str] = &["requestDetails"];

/// version.js:4-15 `getAppVersion()`: the `version` of `package.json` in the working directory,
/// read once per process. The lifted binary must source this from its own build instead.
pub fn get_app_version() -> String {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            // `path.join(process.cwd(), "package.json")`: relative to the working directory,
            // as the original (version.js:7-10); any read or parse error → "0.0.0".
            let pkg = fs::read_to_string("package.json")
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok());
            match pkg {
                Some(v) => v
                    .get("version")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(Into::into)
                    .unwrap_or_else(|| "0.0.0".into()),
                None => "0.0.0".into(),
            }
        })
        .clone()
}

/// version.js:17-20 `timestampSlug(date)`: local time as `YYYYMMDD-HHMMSS`. The offset from UTC
/// in seconds stands in for the local zone (0 in the test harness, which runs under `TZ=UTC`).
pub fn timestamp_slug(clock_ms: i64, utc_offset_secs: i64) -> String {
    // `getMonth()` is 0-based: the original prints `getMonth() + 1`.
    let (y, m, d, hh, mm, ss) = crate::js::utc_parts(clock_ms + utc_offset_secs * 1000);
    format!("{y:04}{:02}{d:02}-{hh:02}{mm:02}{ss:02}", m + 1)
}

/// backup.js:18-24 `makeBackupDir(label)`.
pub fn make_backup_dir(
    backups_dir: &str,
    label: &str,
    now_ms: i64,
    utc_offset_secs: i64,
) -> std::io::Result<String> {
    let ver = get_app_version();
    let slug = format!("{label}-{ver}-{}", timestamp_slug(now_ms, utc_offset_secs));
    let dir = format!("{backups_dir}/{slug}");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// backup.js:26-31 `backupFile(srcPath, destDir, destName = null)`.
pub fn backup_file(src: &str, dest_dir: &str, dest_name: Option<&str>) -> Option<String> {
    if !Path::new(src).exists() {
        return None;
    }
    let name = dest_name.map(Into::into).unwrap_or_else(|| {
        Path::new(src)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    let dest = format!("{dest_dir}/{name}");
    fs::copy(src, &dest).ok()?;
    Some(dest)
}

/// `String.replace(/CREATE TABLE\s+/i, "CREATE TABLE bak.")`: the first match, ASCII
/// case-insensitive.
fn to_backup_schema(sql: &str) -> String {
    let hay = sql.as_bytes();
    let needle = b"create table";
    for i in 0..hay.len().saturating_sub(needle.len()) {
        if hay[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            let mut j = i + needle.len();
            while j < hay.len() && (hay[j] as char).is_ascii_whitespace() {
                j += 1;
            }
            if j > i + needle.len() {
                return format!("{}CREATE TABLE bak.{}", &sql[..i], &sql[j..]);
            }
            return sql.into();
        }
    }
    sql.into()
}

/// backup.js:37-62 `backupDbLite(adapter, destDir, destName = "data.sqlite")`: an empty file
/// attached as `bak`, every table but the excluded ones recreated and copied. Errors of the
/// copy reach the caller; `DETACH` failures are swallowed.
pub fn backup_db_lite(db: &Adapter, dest_dir: &str, dest_name: &str) -> Result<String> {
    let dest = format!("{dest_dir}/{dest_name}");
    let _ = fs::remove_file(&dest);
    let escaped = dest.replace('\'', "''");
    db.exec(&format!("ATTACH DATABASE '{escaped}' AS bak"))?;
    let copied = (|| -> Result<()> {
        let tables = db
            .all("SELECT name, sql FROM main.sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'", &[])?
            .into_iter()
            .filter(|t| {
                let name = t.get("name").and_then(Value::as_str).unwrap_or("");
                !BACKUP_EXCLUDE_TABLES.contains(&name)
            })
            .collect::<Vec<_>>();
        db.transaction(|db| {
            for t in &tables {
                let name = t.get("name").and_then(Value::as_str).unwrap_or("");
                let create_sql = t.get("sql").and_then(Value::as_str).unwrap_or("");
                db.exec(&to_backup_schema(create_sql))?;
                db.exec(&format!("INSERT INTO bak.{name} SELECT * FROM main.{name}"))?;
            }
            Ok(())
        })
    })();
    let _ = db.exec("DETACH DATABASE bak");
    copied?;
    Ok(dest)
}

fn mtime_ms(path: &Path) -> std::io::Result<f64> {
    let meta = fs::metadata(path)?;
    let ms = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    Ok(ms)
}

/// backup.js:64-78 `pruneOldBackups()`: keep the newest `KEEP_BACKUPS` directories (by mtime),
/// remove the rest. Errors reading or removing are swallowed. Names are read in sorted order so
/// two directories with the same mtime keep a stable order.
pub fn prune_old_backups(backups_dir: &str) {
    let dir = Path::new(backups_dir);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<(String, f64)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let mtime = mtime_ms(&e.path()).ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), mtime))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    dirs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (name, _) in dirs.iter().skip(KEEP_BACKUPS) {
        let _ = fs::remove_dir_all(dir.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // node -e 'const f = (s) => s.replace(/CREATE TABLE\s+/i, "CREATE TABLE bak.");
    //   console.log(f("CREATE TABLE IF NOT EXISTS kv (scope TEXT)"), "|", f("create  table t(x)"), "|",
    //     f("CREATE INDEX i ON t"))'
    #[test]
    fn backup_schema_rewrite() {
        assert_eq!(
            to_backup_schema("CREATE TABLE IF NOT EXISTS kv (scope TEXT)"),
            "CREATE TABLE bak.IF NOT EXISTS kv (scope TEXT)"
        );
        assert_eq!(
            to_backup_schema("CREATE INDEX i ON t"),
            "CREATE INDEX i ON t"
        );
    }

    // TZ=UTC node -e 'const d = new Date(1796915340044), p = (n) => String(n).padStart(2, "0");
    //   console.log(`${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}`
    //     + `${p(d.getMinutes())}${p(d.getSeconds())}`)'
    //   => 20261210-150900
    #[test]
    fn slug_is_utc_when_offset_is_zero() {
        assert_eq!(timestamp_slug(1_796_915_340_044, 0), "20261210-150900");
        assert_eq!(
            timestamp_slug(1_796_916_140_446, 7 * 3600),
            "20261210-222220"
        );
    }
}
