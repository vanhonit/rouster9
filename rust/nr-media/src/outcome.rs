//! How a media handler ends: `{ success, response, status, error, usage }` of the original.

use serde_json::Value;

use crate::net::ByteStream;

pub enum Payload {
    Bytes(Vec<u8>),
    /// The provider's body passed on as it arrives.
    Stream(ByteStream),
}

pub struct MediaResponse {
    pub status: u16,
    /// Lowercase names, sorted, as `response.headers.entries()` lists them.
    pub headers: Vec<(String, String)>,
    pub body: Payload,
}

pub enum Outcome {
    Done {
        response: MediaResponse,
        usage: Option<Value>,
    },
    /// The account loop reads `status` and `error` to decide on another account; `response` is
    /// what the client gets when there is none.
    Failed {
        status: u16,
        error: String,
        resets_at_ms: Option<f64>,
        response: MediaResponse,
    },
}

/// An error the original does not catch: it leaves the handler as a rejected promise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thrown {
    pub name: String,
    pub message: String,
}
