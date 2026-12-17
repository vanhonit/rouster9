//! A thrown JavaScript error as the executor sees it (`error.name`, `error.message`): what
//! `execute` rethrows to `chatCore.js` (`error.name === "AbortError"` decides the 499).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecError {
    pub name: String,
    pub message: String,
}

impl ExecError {
    /// `new Error(message)`.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            name: "Error".to_owned(),
            message: message.into(),
        }
    }

    /// `new TypeError(message)`.
    pub fn type_error(message: impl Into<String>) -> Self {
        Self {
            name: "TypeError".to_owned(),
            message: message.into(),
        }
    }

    /// `new DOMException(message, "AbortError")`: what `AbortController.abort()` without a reason
    /// and undici's fetch throw.
    pub fn abort(message: impl Into<String>) -> Self {
        Self {
            name: "AbortError".to_owned(),
            message: message.into(),
        }
    }

    /// The error text the bridged crates return (`"TypeError: message"`, or a plain message for
    /// `Error`): the JS class names the napi bridge raises.
    pub fn from_port(text: &str) -> Self {
        const CLASSES: [&str; 6] = [
            "TypeError",
            "RangeError",
            "SyntaxError",
            "ReferenceError",
            "URIError",
            "EvalError",
        ];
        for class in CLASSES {
            if let Some(message) = text
                .strip_prefix(class)
                .and_then(|rest| rest.strip_prefix(": "))
            {
                return Self {
                    name: class.to_owned(),
                    message: message.to_owned(),
                };
            }
        }
        Self::error(text)
    }

    /// `String(error)`: `${name}: ${message}` as V8 prints an uncaught error.
    pub fn to_string_js(&self) -> String {
        format!("{}: {}", self.name, self.message)
    }
}

/// How `execute` ends without a result: an error the original throws, or a behavior of version 1
/// the port does not serve (ADR-042): the route glue sends such a request to Node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecFailure {
    Thrown(ExecError),
    Unsupported(String),
}

impl From<ExecError> for ExecFailure {
    fn from(error: ExecError) -> Self {
        ExecFailure::Thrown(error)
    }
}

impl From<String> for ExecFailure {
    fn from(text: String) -> Self {
        ExecFailure::Thrown(ExecError::from_port(&text))
    }
}

/// A `NOT_PORTED` placeholder: the function is a stub (the harness counts these as mismatches).
pub fn not_ported(name: &str) -> String {
    format!("NOT_PORTED {name}")
}
