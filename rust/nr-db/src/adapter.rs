//! `src/lib/db/driver.js` + `adapters/nodeSqliteAdapter.js`: the adapter the repositories use.
//!
//! The original is synchronous on one connection (`node:sqlite` `DatabaseSync`). Here every
//! method locks the connection, drives its sqlx future to completion on the calling thread and
//! returns: the ported repositories stay synchronous functions, as in the original.
//!
//! What each method returns is the original's contract:
//! - `run` → `{ changes, lastInsertRowid }`
//! - `get` → the row, or `None`
//! - `all` → every row
//! - `exec` → runs a (possibly multi-statement) string, returns nothing
//! - `transaction(f)` → `SAVEPOINT` / `RELEASE`, `ROLLBACK TO` + `RELEASE` when `f` fails
//!
//! Rows are objects of the columns in `SELECT` order. Strings are made NUL-safe before binding
//! (`driver.js` `withNullByteSafeParams`).
//!
//! A [`Recorder`] sees every `run` / `get` / `all` / `exec` call with its parameters and its
//! result or error: the differential harness compares that trace with the original's. The
//! app installs none.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value, json};
use sqlx::Column;
use sqlx::sqlite::SqliteValueRef;
use sqlx::sqlite::{SqliteArguments, SqliteConnectOptions, SqliteConnection};
use sqlx::{
    Arguments, ConnectOptions, Decode, Row, Sqlite, TypeInfo, ValueRef, query_with, raw_sql,
};
use sqlx_core::sql_str::AssertSqlSafe;
use std::str::FromStr;

use crate::error::{Error, Result};
use crate::schema::PRAGMA_SQL;

/// Receives one JSON object per adapter call (`run`, `get`, `all`, `exec`).
pub trait Recorder: Send {
    fn record(&self, event: Value);
}

/// What the original takes from `Math.random` / `crypto.randomBytes` in this layer.
pub trait RandomSource: Send + Sync {
    /// `Math.random().toString(36).slice(2)`: the savepoint name suffix.
    fn savepoint_suffix(&self) -> String;
    /// `crypto.randomBytes(n)`.
    fn random_bytes(&self, n: usize) -> Vec<u8>;
}

/// The real sources, for the app.
pub struct OsRandom;

impl RandomSource for OsRandom {
    fn savepoint_suffix(&self) -> String {
        // 52 random bits: a 13-character base-36 string, like `Math.random().toString(36)`.
        let mut b = [0u8; 8];
        let _ = getrandom::fill(&mut b);
        let n = u64::from_le_bytes(b) >> 12;
        let s = to_base36(n);
        if s.is_empty() { "0".into() } else { s }
    }

    fn random_bytes(&self, n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        let _ = getrandom::fill(&mut b);
        b
    }
}

fn to_base36(mut n: u64) -> String {
    let mut out = Vec::new();
    while n > 0 {
        out.push(std::char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
    }
    out.into_iter().rev().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunResult {
    pub changes: i64,
    pub last_insert_rowid: i64,
}

pub struct Adapter {
    conn: Mutex<SqliteConnection>,
    recorder: Mutex<Option<Box<dyn Recorder>>>,
    random: Arc<dyn RandomSource>,
    closed: std::sync::atomic::AtomicBool,
}

/// The name the driver log line reports for this engine (driver.js:93 `adapter.driver`).
pub const DRIVER_NAME: &str = "sqlx";

/// The filename SQLx opens. sqlx 0.9 takes the text after `://` as the filename, so a plain
/// path must carry the scheme: `sqlite:///abs/path` is `/abs/path`, `sqlite://rel` is `rel`.
/// An already valid URL (`file:`, `sqlite:`) and the in-memory names pass through unchanged.
fn connect_url(path: &str) -> String {
    if path.contains("://") || path == ":memory:" || path.starts_with("file:") {
        path.to_string()
    } else {
        format!("sqlite://{path}")
    }
}

/// The JS `undefined` marker as a bound parameter: `node:sqlite` refuses it with the same
/// `TypeError` as any other unbindable value.
fn unbindable(i: usize) -> Error {
    Error::Node {
        name: "TypeError",
        code: "ERR_INVALID_ARG_TYPE",
        message: format!(
            "Provided value cannot be bound to SQLite parameter {}.",
            i + 1
        ),
    }
}

/// `fs.mkdirSync(dir, { recursive: true })` for the parent, then open the file, apply the
/// original's pragmas (`nodeSqliteAdapter.js:22-24`).
pub fn open(
    path: &str,
    random: Arc<dyn RandomSource>,
    recorder: Option<Box<dyn Recorder>>,
) -> Result<Adapter> {
    // `new DatabaseSync(path)` opens read-write and creates the file when it is missing
    // (sqlx's default is read-write WITHOUT create: a new file would fail with code 14).
    let options = SqliteConnectOptions::from_str(&connect_url(path))
        .map_err(|e| Error::Sqlite {
            code: 14,
            message: e.to_string(),
        })?
        .create_if_missing(true)
        .busy_timeout(BUSY_TIMEOUT);
    let conn = pollster::block_on(options.connect()).map_err(Error::from)?;
    let adapter = Adapter {
        conn: Mutex::new(conn),
        recorder: Mutex::new(recorder),
        random,
        closed: std::sync::atomic::AtomicBool::new(false),
    };
    // The original applies the pragmas in the adapter's constructor (nodeSqliteAdapter.js:22-24),
    // before the harness wraps the adapter: they are not part of the traced calls.
    adapter.exec_inner(PRAGMA_SQL)?;
    Ok(adapter)
}

/// Open a file to read it (dumps, tests): no pragmas, no recording.
pub fn open_readonly(path: &str) -> Result<Adapter> {
    let options =
        SqliteConnectOptions::from_str(&connect_url(path)).map_err(|e| Error::Sqlite {
            code: 14,
            message: e.to_string(),
        })?;
    let conn = pollster::block_on(options.read_only(true).connect()).map_err(Error::from)?;
    Ok(Adapter {
        conn: Mutex::new(conn),
        recorder: Mutex::new(None),
        random: Arc::new(OsRandom),
        closed: std::sync::atomic::AtomicBool::new(false),
    })
}

impl Adapter {
    pub fn driver_name(&self) -> &'static str {
        DRIVER_NAME
    }

    pub fn set_recorder(&self, recorder: Box<dyn Recorder>) {
        *self.recorder.lock().unwrap_or_else(|p| p.into_inner()) = Some(recorder);
    }

    fn record(&self, event: Value) {
        let guard = self.recorder.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(r) = guard.as_ref() {
            r.record(event);
        }
    }

    fn lock(&self) -> MutexGuard<'_, SqliteConnection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `run(sql, params)`: `{"m":"run","sql","p","r"|"e"}`.
    pub fn run(&self, sql: &str, params: &[Value]) -> Result<RunResult> {
        let params: Vec<Value> = params.iter().map(strip_null_bytes).collect();
        let result = self
            .ensure_open()
            .and_then(|()| self.run_inner(sql, &params));
        self.record(match &result {
            Ok(r) => json!({
                "m": "run",
                "sql": sql,
                "p": params,
                "r": { "changes": r.changes, "lastInsertRowid": r.last_insert_rowid },
            }),
            Err(e) => json!({ "m": "run", "sql": sql, "p": params, "e": e.to_trace() }),
        });
        result
    }

    /// `get(sql, params)`: the row or `None`; recorded as a list of 0 or 1 rows.
    pub fn get(&self, sql: &str, params: &[Value]) -> Result<Option<Value>> {
        let params: Vec<Value> = params.iter().map(strip_null_bytes).collect();
        let result = self
            .ensure_open()
            .and_then(|()| self.query_inner(sql, &params))
            .map(|rows| rows.into_iter().next());
        self.record(match &result {
            Ok(row) => json!({ "m": "get", "sql": sql, "p": params, "r": row.clone().map(|r| vec![r]).unwrap_or_default() }),
            Err(e) => json!({ "m": "get", "sql": sql, "p": params, "e": e.to_trace() }),
        });
        result
    }

    /// `all(sql, params)`: every row.
    pub fn all(&self, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        let params: Vec<Value> = params.iter().map(strip_null_bytes).collect();
        let result = self
            .ensure_open()
            .and_then(|()| self.query_inner(sql, &params));
        self.record(match &result {
            Ok(rows) => json!({ "m": "all", "sql": sql, "p": params, "r": rows }),
            Err(e) => json!({ "m": "all", "sql": sql, "p": params, "e": e.to_trace() }),
        });
        result
    }

    /// `exec(sql)`: one or more statements, no parameters (`db.exec`).
    pub fn exec(&self, sql: &str) -> Result<()> {
        let result = self.ensure_open().and_then(|()| self.exec_inner(sql));
        self.record(match &result {
            Ok(()) => json!({ "m": "exec", "sql": sql, "p": [], "r": null }),
            Err(e) => json!({ "m": "exec", "sql": sql, "p": [], "e": e.to_trace() }),
        });
        result
    }

    /// `transaction(fn)` (nodeSqliteAdapter.js:63-79): a savepoint around `fn`; a failure
    /// rolls back and rethrows. The savepoint statements are not recorded, as in the original.
    pub fn transaction<T>(&self, f: impl FnOnce(&Adapter) -> Result<T>) -> Result<T> {
        // nodeSqliteAdapter.js:66-67: the name is drawn first, then a closed database refuses.
        let sp = format!("sp_{}", self.random.savepoint_suffix());
        self.ensure_open()?;
        self.exec_inner(&format!("SAVEPOINT {sp}"))?;
        match f(self) {
            Ok(value) => {
                self.exec_inner(&format!("RELEASE {sp}"))?;
                Ok(value)
            }
            Err(e) => {
                let _ = self.exec_inner(&format!("ROLLBACK TO {sp}"));
                let _ = self.exec_inner(&format!("RELEASE {sp}"));
                Err(e)
            }
        }
    }

    /// node:sqlite after `close()`: every call fails with `ERR_INVALID_STATE`.
    fn ensure_open(&self) -> Result<()> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::Node {
                name: "Error",
                code: "ERR_INVALID_STATE",
                message: "database is not open".to_string(),
            });
        }
        Ok(())
    }

    /// `gracefulClose()` (nodeSqliteAdapter.js:41-45): a last WAL checkpoint, then the database
    /// is closed for good. Neither goes through the recorded interface, as in the original.
    pub fn graceful_close(&self) {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.checkpoint();
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// `PRAGMA wal_checkpoint(TRUNCATE)` (close / periodic), errors ignored by the caller.
    pub fn checkpoint(&self) {
        let _ = self.exec_inner("PRAGMA wal_checkpoint(TRUNCATE)");
    }

    /// nodeSqliteAdapter.js:36-39: the period of the WAL checkpoint interval. It is unref'd in
    /// the original (it does not keep the process alive); the production wiring starts it, the
    /// probe runtime has no intervals.
    pub const CHECKPOINT_INTERVAL_MS: i64 = 60_000;

    /// Run a dynamic SQL text. sqlx 0.9 refuses non-literal SQL unless it is asserted safe.
    ///
    /// SECURITY AUDIT (why the assertion holds): this adapter is the single place the ported
    /// layer talks to SQLite, exactly as `adapter.run/get/all/exec` is in the original. Every
    /// VALUE is bound as a parameter ([`bind`]); user-controlled data never reaches the SQL
    /// text. The texts that are built at run time interpolate only fixed identifiers from the
    /// ported source: table and column names of `TABLES`, the savepoint name (generated here),
    /// and the backup path in `ATTACH DATABASE '<path>'` with every `'` doubled
    /// (`backup.js:46`). This mirrors the original's own trust model; the SQL strings are the
    /// original's, compared statement by statement by the differential harness.
    fn exec_inner(&self, sql: &str) -> Result<()> {
        let mut conn = self.lock();
        pollster::block_on(raw_sql(AssertSqlSafe(intern(sql))).execute(&mut *conn))
            .map(|_| ())
            .map_err(Error::from)
    }

    fn run_inner(&self, sql: &str, params: &[Value]) -> Result<RunResult> {
        let mut conn = self.lock();
        let args = bind(params)?;
        pollster::block_on(query_with(AssertSqlSafe(intern(sql)), args).execute(&mut *conn))
            .map_err(Error::from)?;
        // `changes` and `lastInsertRowid` of the statement just run, read on the same
        // connection before anything else can run.
        let rows = pollster::block_on(
            query_with(
                "SELECT changes() AS changes, last_insert_rowid() AS lastInsertRowid",
                SqliteArguments::default(),
            )
            .fetch_all(&mut *conn),
        )
        .map_err(Error::from)?;
        let row = &rows[0];
        let read = |i: usize| {
            <i64 as Decode<Sqlite>>::decode(row.try_get_raw(i).map_err(Error::from)?).map_err(|e| {
                Error::Sqlite {
                    code: 1,
                    message: e.to_string(),
                }
            })
        };
        Ok(RunResult {
            changes: read(0)?,
            last_insert_rowid: read(1)?,
        })
    }

    fn query_inner(&self, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        let mut conn = self.lock();
        let args = bind(params)?;
        let rows =
            pollster::block_on(query_with(AssertSqlSafe(intern(sql)), args).fetch_all(&mut *conn))
                .map_err(Error::from)?;
        rows.iter().map(row_to_json).collect()
    }
}

/// `stripNullBytes` (helpers/nullBytes.js) applied to each bound value.
fn strip_null_bytes(v: &Value) -> Value {
    match v {
        Value::String(s) if s.contains('\0') => Value::String(s.replace('\0', "")),
        other => other.clone(),
    }
}

/// Give a statement text a `'static` lifetime by interning it: sqlx 0.9 only takes dynamic SQL
/// through `AssertSqlSafe(&'static str)`. The ported layer runs a fixed set of statement texts
/// (sqlx's own statement cache keys on them), so each distinct text is kept once per process.
fn intern(sql: &str) -> &'static str {
    static INTERNED: Mutex<Option<std::collections::HashSet<&'static str>>> = Mutex::new(None);
    let mut guard = INTERNED.lock().unwrap_or_else(|p| p.into_inner());
    let set = guard.get_or_insert_with(std::collections::HashSet::new);
    if let Some(s) = set.get(sql) {
        return s;
    }
    let leaked: &'static str = Box::leak(sql.to_string().into_boxed_str());
    set.insert(leaked);
    leaked
}

/// Bind like `node:sqlite`: integer, float, text and NULL; `undefined`, booleans and anything
/// else are refused with Node's `TypeError` naming the 1-based parameter.
///
/// Known difference, on purpose for now: sqlx binds a missing trailing parameter as NULL and
/// ignores extra values, where `node:sqlite` throws (`SQLITE_RANGE` for extras). The SQL trace
/// comparison shows any such mismatch in the parameters themselves.
fn bind(params: &[Value]) -> Result<SqliteArguments> {
    let mut args = SqliteArguments::default();
    for (i, p) in params.iter().enumerate() {
        // `undefined` (the marker) is refused first: sqlx would bind it as NULL.
        if crate::js::is_undefined(p) {
            return Err(unbindable(i));
        }
        let add = |args: &mut SqliteArguments| match p {
            Value::Null => args.add(Option::<String>::None),
            // node:sqlite binds every JS number as REAL (JS has only doubles; an integral one
            // is `typeof` real too). A column's affinity then converts it as SQLite does: an
            // INTEGER column stores the integer, a TEXT column the text SQLite formats ("5.0"
            // for 5), so binding an integer as INTEGER here would store different text.
            Value::Number(n) => args.add(n.as_f64().ok_or_else(|| unbindable(i))?),
            Value::String(s) => args.add(s.as_str()),
            _ => Err(unbindable(i).into()),
        };
        add(&mut args).map_err(|_e: sqlx::error::BoxDynError| unbindable(i))?;
    }
    Ok(args)
}

/// One column as `node:sqlite` returns it: INTEGER and REAL are JS numbers (an integer
/// beyond ±2^53 cannot be one and throws `ERR_OUT_OF_RANGE`), TEXT is a string.
fn value_to_json(v: SqliteValueRef<'_>) -> Result<Value> {
    // NULL first: sqlx reports a NULL value with its column's DECLARED type (so that
    // `Option<T>` decodes), where node:sqlite reports the value's own storage class.
    if v.is_null() {
        return Ok(Value::Null);
    }
    let kind = v.type_info().name().to_string();
    Ok(match kind.as_str() {
        "NULL" => Value::Null,
        "INTEGER" => {
            let i = <i64 as Decode<Sqlite>>::decode(v).map_err(|e| Error::Sqlite {
                code: 1,
                message: e.to_string(),
            })?;
            if i.abs() > 9_007_199_254_740_991 {
                return Err(Error::Node {
                    name: "RangeError",
                    code: "ERR_OUT_OF_RANGE",
                    message: format!(
                        "Value is too large to be represented as a JavaScript number: {i}"
                    ),
                });
            }
            Value::from(i)
        }
        "REAL" => {
            let f = <f64 as Decode<Sqlite>>::decode(v).map_err(|e| Error::Sqlite {
                code: 1,
                message: e.to_string(),
            })?;
            number_value(f)
        }
        "TEXT" => {
            let s = <String as Decode<Sqlite>>::decode(v).map_err(|e| Error::Sqlite {
                code: 1,
                message: e.to_string(),
            })?;
            Value::String(s)
        }
        _ => {
            return Err(Error::Sqlite {
                code: 1,
                message: format!("unsupported column type {kind}"),
            });
        }
    })
}

/// A JS number as JSON: `JSON.stringify(2.0)` prints `2`.
fn number_value(f: f64) -> Value {
    if f == f.trunc() && f.is_finite() {
        Value::from(f as i64)
    } else {
        serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

fn row_to_json(row: &sqlx::sqlite::SqliteRow) -> Result<Value> {
    let mut out = Map::new();
    for (i, col) in row.columns().iter().enumerate() {
        out.insert(
            col.name().to_string(),
            value_to_json(row.try_get_raw(i).map_err(Error::from)?)?,
        );
    }
    Ok(Value::Object(out))
}

/// The connection's `PRAGMA busy_timeout`, so a locked file waits like the original (5000 ms).
pub const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Adapter {
        open("sqlite::memory:", Arc::new(OsRandom), None).unwrap()
    }

    #[test]
    fn run_get_all_and_transaction() {
        let db = mem();
        db.exec("CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)")
            .unwrap();
        let r = db.run("INSERT INTO t(b) VALUES(?)", &[json!("x")]).unwrap();
        assert_eq!(
            r,
            RunResult {
                changes: 1,
                last_insert_rowid: 1
            }
        );
        let row = db
            .get("SELECT a, b FROM t WHERE a = ?", &[json!(1)])
            .unwrap()
            .unwrap();
        assert_eq!(row, json!({"a": 1, "b": "x"}));
        let e = db
            .transaction(|db| -> Result<()> {
                db.run("INSERT INTO t(b) VALUES('y')", &[])?;
                Err(Error::custom("X", "boom", json!({})))
            })
            .unwrap_err();
        assert_eq!(e.message(), "boom");
        assert_eq!(db.all("SELECT a FROM t", &[]).unwrap().len(), 1);
    }

    #[test]
    fn null_bytes_and_unbindable_values() {
        let db = mem();
        db.exec("CREATE TABLE t(b TEXT)").unwrap();
        db.run("INSERT INTO t(b) VALUES(?)", &[json!("a\0b")])
            .unwrap();
        assert_eq!(
            db.get("SELECT b FROM t", &[]).unwrap().unwrap()["b"],
            json!("ab")
        );
        let e = db
            .run("INSERT INTO t(b) VALUES(?)", &[json!(true)])
            .unwrap_err();
        assert_eq!(e.code(), Some("ERR_INVALID_ARG_TYPE"));
        assert_eq!(
            e.message(),
            "Provided value cannot be bound to SQLite parameter 1."
        );
    }

    // node:sqlite reports each column value's own storage class: NULL is null, whatever the
    // column's declared type, and a value stored with another class than the column's is that
    // class (sqlx reports a NULL value with the column's DECLARED type instead, so a NULL TEXT
    // column decoded as "" and a NULL INTEGER column as 0). It also binds every JS number as
    // REAL, so a number bound into a TEXT column is stored as the text "5.0", and into a
    // column without affinity as a REAL.
    //
    // node -e 'const {DatabaseSync}=require("node:sqlite");const d=new DatabaseSync(":memory:");
    //   d.exec("CREATE TABLE t(a TEXT, b INTEGER, c REAL, d)");
    //   d.prepare("INSERT INTO t VALUES(?,?,?,?)").run(null,null,null,null);
    //   console.log(JSON.stringify(d.prepare("SELECT * FROM t").get()));
    //   d.prepare("INSERT INTO t(a, b, d) VALUES(?, ?, ?)").run(5, "abc", 7);
    //   console.log(JSON.stringify(d.prepare("SELECT a, b, d, typeof(d) AS td FROM t WHERE a IS NOT NULL").get()))'
    //   => {"a":null,"b":null,"c":null,"d":null}   {"a":"5.0","b":"abc","d":7,"td":"real"}
    #[test]
    fn column_values_come_back_with_their_own_storage_class() {
        let db = mem();
        db.exec("CREATE TABLE t(a TEXT, b INTEGER, c REAL, d)")
            .unwrap();
        db.run(
            "INSERT INTO t VALUES(?, ?, ?, ?)",
            &[json!(null), json!(null), json!(null), json!(null)],
        )
        .unwrap();
        assert_eq!(
            db.get("SELECT a, b, c, d FROM t", &[]).unwrap().unwrap(),
            json!({ "a": null, "b": null, "c": null, "d": null })
        );
        db.run(
            "INSERT INTO t(a, b, d) VALUES(?, ?, ?)",
            &[json!(5), json!("abc"), json!(7)],
        )
        .unwrap();
        assert_eq!(
            db.get(
                "SELECT a, b, d, typeof(d) AS td FROM t WHERE a IS NOT NULL",
                &[]
            )
            .unwrap()
            .unwrap(),
            json!({ "a": "5.0", "b": "abc", "d": 7, "td": "real" })
        );
    }
}
