use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JSError {
    pub name: String,
    pub code: Option<String>,
    pub message: String,
}

impl fmt::Display for JSError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl From<JSError> for String {
    fn from(error: JSError) -> Self {
        error.to_string()
    }
}

pub fn type_error(message: impl Into<String>) -> JSError {
    JSError {
        name: "TypeError".into(),
        code: None,
        message: message.into(),
    }
}
