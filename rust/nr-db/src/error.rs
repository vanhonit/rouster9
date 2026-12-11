//! The error type of the DB layer: what the original's code can observe of a failure.
//!
//! A SQLite failure carries Node's `node:sqlite` fields (`code`, `errcode`, `errstr`,
//! `message`), a value Node cannot bind carries Node's `TypeError`, and an error the original's
//! code throws itself carries its class name, `code`, message and extra own properties.

use serde_json::{Value, json};

use crate::errors::{node_error, sqlite_error};

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// A SQLite result code: the extended code (as `sqlite3_extended_errcode`) and message.
    Sqlite { code: i64, message: String },
    /// Node refused to bind a value (`ERR_INVALID_ARG_TYPE`) or read one (`ERR_OUT_OF_RANGE`).
    Node {
        name: &'static str,
        code: &'static str,
        message: String,
    },
    /// An error thrown by the original's own code: its class `name`, its `code` property when
    /// it has one, its message and its other own properties (boxed: it is the largest variant).
    Custom(Box<CustomError>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CustomError {
    pub name: String,
    pub code: Option<String>,
    pub message: String,
    pub extra: Value,
}

impl Error {
    /// `new Error(message)` with `err.code = code` (connectionsRepo.js:203-210).
    pub fn custom(code: &str, message: impl Into<String>, extra: Value) -> Self {
        Self::Custom(Box::new(CustomError {
            name: "Error".into(),
            code: Some(code.into()),
            message: message.into(),
            extra,
        }))
    }

    /// `class X extends Error`: `new X(message)` with own properties.
    pub fn named(name: &str, message: impl Into<String>, extra: Value) -> Self {
        Self::Custom(Box::new(CustomError {
            name: name.into(),
            code: None,
            message: message.into(),
            extra,
        }))
    }

    /// A plain `new Error(message)` or a Node system error thrown by the filesystem.
    pub fn plain(message: impl Into<String>) -> Self {
        Self::Custom(Box::new(CustomError {
            name: "Error".into(),
            code: None,
            message: message.into(),
            extra: json!({}),
        }))
    }

    /// The class name (`err.name`).
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Sqlite { .. } => Some("Error"),
            Self::Node { name, .. } => Some(name),
            Self::Custom(c) => Some(&c.name),
        }
    }

    /// The `code` property the original's code reads (`err.code === ...`).
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Sqlite { .. } => Some("ERR_SQLITE_ERROR"),
            Self::Node { code, .. } => Some(code),
            Self::Custom(c) => c.code.as_deref(),
        }
    }

    /// An own property the original's code reads (`err.existingId`).
    pub fn property(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Custom(c) => c.extra.get(key),
            _ => None,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Sqlite { message, .. } => message,
            Self::Node { message, .. } => message,
            Self::Custom(c) => &c.message,
        }
    }

    /// The error as a test harness records it.
    pub fn to_trace(&self) -> Value {
        match self {
            Self::Sqlite { code, message } => sqlite_error(*code, message),
            Self::Node {
                name,
                code,
                message,
            } => node_error(name, code, message),
            Self::Custom(c) => {
                // Key order is Node's own: name, code (when the error has one), message, then
                // the other own properties in insertion order.
                let mut out = serde_json::Map::new();
                out.insert("name".into(), Value::from(c.name.as_str()));
                if let Some(code) = &c.code {
                    out.insert("code".into(), Value::from(code.as_str()));
                }
                out.insert("message".into(), Value::from(c.message.as_str()));
                if let Some(extra) = c.extra.as_object() {
                    out.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
                Value::Object(out)
            }
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for Error {}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::Database(db) => Self::Sqlite {
                code: db.code().and_then(|c| c.parse::<i64>().ok()).unwrap_or(1),
                message: db.message().to_string(),
            },
            other => Self::Sqlite {
                code: 1,
                message: other.to_string(),
            },
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        // Node system errors: `Error` with the libuv `code` property.
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => "ENOENT",
            std::io::ErrorKind::PermissionDenied => "EACCES",
            std::io::ErrorKind::AlreadyExists => "EEXIST",
            _ => "UNKNOWN",
        };
        Self::custom(code, format!("{code}: {}", e), json!({}))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
