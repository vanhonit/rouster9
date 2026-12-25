//! The transport seam: `proxyAwareFetch(url, options, proxyOptions)` of `utils/proxyFetch.js`
//! stands behind a trait (ADR-042, ADR-009: no `reqwest` or `wreq` type reaches the executor).
//! The harness answers from a script; production (unit F4) answers over reqwest with rustls.

use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;
use serde_json::Value;

use crate::abort::AbortSignal;
use crate::error::ExecError;

/// One upstream call as the executor makes it.
#[derive(Clone)]
pub struct UpstreamRequest {
    pub method: String,
    pub url: String,
    /// Insertion order of the headers object the executor built.
    pub headers: Vec<(String, String)>,
    /// `options.body`: the JSON text of the transformed body (`None` when `JSON.stringify`
    /// answered `undefined`).
    pub body: Option<String>,
    /// `options.signal`: the merged signal (`AbortSignal.any([signal, connectCtrl.signal])`).
    pub signal: AbortSignal,
    /// `proxyOptions` as the caller built it (undefined marker, null or an object), with the
    /// executor's `forceFreshSocket: true` overlay when a retry asked for a fresh socket.
    pub proxy_options: Value,
    /// A `directFetch` function was given (the Claude Code TLS wire).
    pub direct_fetch: bool,
}

/// The response body as bytes, in the chunks the upstream sent.
pub type BodyStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, ExecError>> + Send>>;

/// What `fetch` resolves to, as far as the executor and the handlers read it.
pub struct UpstreamResponse {
    pub status: u16,
    /// `[...response.headers.entries()]`: normalized (lowercase names, sorted, joined values).
    pub headers: Vec<(String, String)>,
    pub body: BodyStream,
}

impl UpstreamResponse {
    /// `response.ok`: status in 200..=299.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// `response.headers.get(name)`.
    pub fn header(&self, name: &str) -> Option<&str> {
        crate::headers::get_header(&self.headers, name)
    }
}

/// Reads the body to its end (`await response.text()` without the decoding step): the bytes
/// in order, or the stream's error.
pub async fn read_body(response: &mut UpstreamResponse) -> Result<Vec<u8>, ExecError> {
    use futures_util::StreamExt as _;
    let mut out = Vec::new();
    while let Some(chunk) = response.body.next().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// One entry per address: the image as a `data:` address, or `None` when it was refused or failed.
pub type InlinedImages = Result<Vec<Option<String>>, String>;

pub trait Transport: Send {
    /// `fetchImageAsBase64(url, { timeoutMs })` for each address, side by side. The addresses come
    /// from the client: an implementation must refuse private networks. A transport without such a
    /// guard keeps this answer, and the executor turns it into `Unsupported(reason)`.
    fn inline_images(
        &mut self,
        _urls: Vec<String>,
        _timeout_ms: u64,
    ) -> Pin<Box<dyn Future<Output = InlinedImages> + Send + '_>> {
        Box::pin(async { Err("this transport has no guarded image fetch".to_owned()) })
    }

    /// Answered before every call: `Err(reason)` is a boundary of version 1 (a proxy option the
    /// direct transport does not serve): the executor turns it into `Unsupported(reason)`.
    fn supports(&self, request: &UpstreamRequest) -> Result<(), String>;

    /// `proxyAwareFetch(url, options, proxyOptions)`: `Err` is what the fetch rejects with
    /// (a network error, or `signal.reason` when the signal aborted).
    fn fetch(
        &mut self,
        request: UpstreamRequest,
    ) -> Pin<Box<dyn Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>>;
}
