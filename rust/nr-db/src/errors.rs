//! SQLite result codes as Node's `node:sqlite` reports them: the thrown error carries
//! `code: "ERR_SQLITE_ERROR"`, the numeric extended code in `errcode`, and `sqlite3ErrName` /
//! `sqlite3_errstr` texts in `message`-independent fields.
//!
//! sqlx exposes only the extended code (a number) and the message, so the two texts are rebuilt
//! from the official result-code list (sqlite3.h).

/// `(name, errstr)` for a base result code (the low 8 bits).
fn base(code: i64) -> (&'static str, &'static str) {
    match code {
        1 => ("SQLITE_ERROR", "SQL logic error"),
        2 => ("SQLITE_INTERNAL", "internal error"),
        3 => ("SQLITE_PERM", "access permission denied"),
        4 => ("SQLITE_ABORT", "callback requested query abort"),
        5 => ("SQLITE_BUSY", "database is locked"),
        6 => ("SQLITE_LOCKED", "database table is locked"),
        7 => ("SQLITE_NOMEM", "out of memory"),
        8 => ("SQLITE_READONLY", "attempt to write a readonly database"),
        9 => ("SQLITE_INTERRUPT", "interrupted"),
        10 => ("SQLITE_IOERR", "disk I/O error"),
        11 => ("SQLITE_CORRUPT", "database disk image is malformed"),
        12 => ("SQLITE_NOTFOUND", "unknown opcode"),
        13 => ("SQLITE_FULL", "database or disk is full"),
        14 => ("SQLITE_CANTOPEN", "unable to open database file"),
        15 => ("SQLITE_PROTOCOL", "locking protocol error"),
        16 => ("SQLITE_EMPTY", "table contains no data"),
        17 => ("SQLITE_SCHEMA", "database schema has changed"),
        18 => ("SQLITE_TOOBIG", "string or blob too big"),
        19 => ("SQLITE_CONSTRAINT", "constraint failed"),
        20 => ("SQLITE_MISMATCH", "datatype mismatch"),
        21 => ("SQLITE_MISUSE", "bad parameter or other API misuse"),
        22 => ("SQLITE_NOLFS", "large file support is disabled"),
        23 => ("SQLITE_AUTH", "authorization denied"),
        24 => ("SQLITE_FORMAT", "auxiliary database format error"),
        25 => ("SQLITE_RANGE", "column index out of range"),
        26 => ("SQLITE_NOTADB", "file is not a database"),
        27 => ("SQLITE_NOTICE", "notification"),
        28 => ("SQLITE_WARNING", "warning"),
        _ => ("SQLITE_UNKNOWN", "unknown error"),
    }
}

/// The second-level name of an extended code: `<BASE>_<N>` where the official list has no
/// dedicated name.
pub fn extended_name(code: i64) -> String {
    let (b, n) = (code & 0xff, code >> 8);
    match (b, n) {
        (1, 2) => "SQLITE_ERROR_MISSING_COLLSEQ".into(),
        (1, 3) => "SQLITE_ERROR_RETRY".into(),
        (1, 4) => "SQLITE_ERROR_SNAPSHOT".into(),
        (3, 1) => "SQLITE_PERM_AUTO_REINDEX".into(),
        (3, 2) => "SQLITE_PERM_ANALYZE".into(),
        (3, 3) => "SQLITE_PERM_ATTACH".into(),
        (3, 4) => "SQLITE_PERM_DETACH".into(),
        (3, 5) => "SQLITE_PERM_WRITABLE_SCHEMA".into(),
        (4, 1) => "SQLITE_ABORT_ROLLBACK".into(),
        (5, 1) => "SQLITE_BUSY_RECOVERY".into(),
        (5, 2) => "SQLITE_BUSY_SNAPSHOT".into(),
        (5, 3) => "SQLITE_BUSY_TIMEOUT".into(),
        (6, 1) => "SQLITE_LOCKED_SHAREDCACHE".into(),
        (6, 2) => "SQLITE_LOCKED_VTAB".into(),
        (10, 1..=33) => format!("SQLITE_IOERR_{}", IOERR_NAMES[(n - 1) as usize]),
        (11, 2) => "SQLITE_CORRUPT_VTAB".into(),
        (11, 3) => "SQLITE_CORRUPT_SEQUENCE".into(),
        (11, 4) => "SQLITE_CORRUPT_INDEX".into(),
        (13, 1) => "SQLITE_FULL_ERRCODE".into(),
        (14, 1) => "SQLITE_CANTOPEN_NOTEMPDIR".into(),
        (14, 2) => "SQLITE_CANTOPEN_ISDIR".into(),
        (14, 3) => "SQLITE_CANTOPEN_FULLPATH".into(),
        (14, 4) => "SQLITE_CANTOPEN_CONVPATH".into(),
        (14, 5) => "SQLITE_CANTOPEN_SYMLINK".into(),
        (17, 1) => "SQLITE_SCHEMA_TEMP".into(),
        (19, 1) => "SQLITE_CONSTRAINT_CHECK".into(),
        (19, 2) => "SQLITE_CONSTRAINT_COMMITHOOK".into(),
        (19, 3) => "SQLITE_CONSTRAINT_FOREIGNKEY".into(),
        (19, 4) => "SQLITE_CONSTRAINT_FUNCTION".into(),
        (19, 5) => "SQLITE_CONSTRAINT_NOTNULL".into(),
        (19, 6) => "SQLITE_CONSTRAINT_PRIMARYKEY".into(),
        (19, 7) => "SQLITE_CONSTRAINT_TRIGGER".into(),
        (19, 8) => "SQLITE_CONSTRAINT_UNIQUE".into(),
        (19, 9) => "SQLITE_CONSTRAINT_VTAB".into(),
        (19, 10) => "SQLITE_CONSTRAINT_ROWID".into(),
        (19, 11) => "SQLITE_CONSTRAINT_PINNED".into(),
        (19, 12) => "SQLITE_CONSTRAINT_DATATYPE".into(),
        (20, 1) => "SQLITE_MISMATCH_DIRECT".into(),
        (27, 1) => "SQLITE_NOTICE_RECOVER_WAL".into(),
        (27, 2) => "SQLITE_NOTICE_RECOVER_ROLLBACK".into(),
        (28, 1) => "SQLITE_WARNING_AUTOINDEX".into(),
        (b, 0) => base(b).0.to_string(),
        (b, n) => format!("{}_{}", base(b).0, n),
    }
}

/// `SQLITE_IOERR_*` second-level names, by offset.
const IOERR_NAMES: &[&str] = &[
    "READ",
    "SHORT_READ",
    "WRITE",
    "FSYNC",
    "DIR_FSYNC",
    "TRUNCATE",
    "FSTAT",
    "UNLOCK",
    "RDLOCK",
    "DELETE",
    "BLOCKED",
    "NOMEM",
    "ACCESS",
    "CHECKRESERVEDLOCK",
    "LOCK",
    "CLOSE",
    "DIR_CLOSE",
    "SHMOPEN",
    "SHMSIZE",
    "SHMLOCK",
    "SHMMAP",
    "SEEK",
    "DELETE_NOENT",
    "MMAP",
    "GETTEMPPATH",
    "CONVPATH",
    "VNODE",
    "AUTH",
    "BEGIN_ATOMIC",
    "COMMIT_ATOMIC",
    "ROLLBACK_ATOMIC",
    "DATA",
    "CORRUPTFS",
];

/// The shape of a `node:sqlite` error for an extended result code, as the trace records it.
pub fn sqlite_error(code: i64, message: &str) -> serde_json::Value {
    let (_, errstr) = base(code & 0xff);
    // Key order is what `Object.keys(err)` gives on Node for a `node:sqlite` error.
    serde_json::json!({
        "name": "Error",
        "code": "ERR_SQLITE_ERROR",
        "message": message,
        "errcode": code,
        "errstr": errstr,
    })
}

/// A non-SQLite error as Node's `node:sqlite` throws it (`TypeError`, `RangeError`, …).
pub fn node_error(name: &str, code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({ "name": name, "code": code, "message": message })
}

#[cfg(test)]
mod tests {
    use super::*;

    // rust/testkit/a3-node-sqlite-probe.mjs, run on Node v24.19.0:
    // dup pk => {"code":"ERR_SQLITE_ERROR","errcode":1555,"errstr":"constraint failed","message":"UNIQUE constraint failed: t.a"}
    #[test]
    fn matches_node_probe_output() {
        let e = sqlite_error(1555, "UNIQUE constraint failed: t.a");
        assert_eq!(e["errcode"], 1555);
        assert_eq!(e["errstr"], "constraint failed");
        assert_eq!(e["code"], "ERR_SQLITE_ERROR");
        assert_eq!(extended_name(1555), "SQLITE_CONSTRAINT_PRIMARYKEY");
        let e = sqlite_error(1299, "NOT NULL constraint failed: t.b");
        assert_eq!(e["errstr"], "constraint failed");
        let e = sqlite_error(1, "no such table: nope");
        assert_eq!(e["errstr"], "SQL logic error");
        let e = sqlite_error(25, "column index out of range");
        assert_eq!(e["errstr"], "column index out of range");
    }
}
