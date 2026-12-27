//! What a media handler needs from outside: the network, the clock and the account it runs on.

use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;
use serde_json::Value;

/// One field of a `FormData` body, in the order the original appends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text {
        name: String,
        value: String,
    },
    File {
        name: String,
        file_name: String,
        content_type: String,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    None,
    Text(String),
    Bytes(Vec<u8>),
    /// The transport chooses the boundary and writes the `content-type`.
    Multipart(Vec<Part>),
}

/// One `fetch` of the original.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    /// The order in which the original builds its headers object.
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// `AbortSignal.timeout(ms)`, where the original sets one.
    pub timeout_ms: Option<u64>,
    /// `redirect: "error"`: a redirect is a failed fetch.
    pub refuse_redirects: bool,
    /// The address came out of an answer, not out of the settings: the transport must refuse
    /// private networks. The original asks without that guard.
    pub public_only: bool,
}

impl Request {
    /// A plain `fetch(url)` of an address found in a provider's answer.
    pub fn get_public(url: String) -> Self {
        Self {
            method: "GET",
            url,
            headers: Vec::new(),
            body: Body::None,
            timeout_ms: None,
            refuse_redirects: false,
            public_only: true,
        }
    }

    /// A JSON `POST`, the shape of nearly every call here.
    pub fn post(url: String, headers: Vec<(String, String)>, body: String) -> Self {
        Self {
            method: "POST",
            url,
            headers,
            body: Body::Text(body),
            timeout_ms: None,
            refuse_redirects: false,
            public_only: false,
        }
    }
}

/// What `fetch` rejects with, `error.cause` included: the client reads both.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchError {
    pub name: String,
    pub message: String,
    pub cause_code: Option<String>,
    pub cause_message: Option<String>,
}

pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, FetchError>> + Send>>;

pub struct Reply {
    pub status: u16,
    /// Lowercase names, as `response.headers` gives them.
    pub headers: Vec<(String, String)>,
    pub body: ByteStream,
}

impl Reply {
    /// `response.ok`.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// `response.headers.get(name)`; `name` in lowercase.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }

    /// `response.arrayBuffer()`.
    pub async fn bytes(&mut self) -> Result<Vec<u8>, FetchError> {
        use futures_util::StreamExt as _;
        let mut out = Vec::new();
        while let Some(chunk) = self.body.next().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(out)
    }

    /// `response.text()`: UTF-8 without a leading byte order mark, bad bytes replaced.
    pub async fn text(&mut self) -> Result<String, FetchError> {
        let bytes = self.bytes().await?;
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub trait Net: Sync {
    fn fetch(&self, request: Request) -> impl Future<Output = Result<Reply, FetchError>> + Send;
    /// `fetchPublic` (src/shared/utils/ssrfGuard.js): only the public internet, or the origin of
    /// `trusted`, which the settings of this server name. Every redirect is checked again. A key is
    /// never carried to another origin; the original does that (ADR-062).
    fn fetch_guarded(
        &self,
        request: Request,
        trusted: &str,
        max_redirects: u64,
    ) -> impl Future<Output = Result<Reply, FetchError>> + Send;
    fn sleep(&self, ms: u64) -> impl Future<Output = ()> + Send;
    /// `Date.now()`.
    fn now_ms(&self) -> f64;
    /// `crypto.randomUUID()`.
    fn uuid(&self) -> String;
}

/// The account a request runs on: `executor.refreshCredentials` and the callbacks of the caller.
pub trait Account: Sync {
    /// `refreshWithRetry(() => executor.refreshCredentials(credentials))`: the new credentials,
    /// `None` when there is nothing to refresh or the provider refused.
    fn refresh(&self, credentials: &Value) -> impl Future<Output = Option<Value>> + Send;
    /// `onCredentialsRefreshed`.
    fn refreshed(&self, credentials: &Value) -> impl Future<Output = ()> + Send;
    /// `onRequestSuccess`.
    fn succeeded(&self) -> impl Future<Output = ()> + Send;
    /// `onUsage`: the token counts of an image request.
    fn used(&self, _tokens: &Value) -> impl Future<Output = ()> + Send {
        std::future::ready(())
    }
}
