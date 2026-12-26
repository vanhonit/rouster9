//! The dashboard pages in standalone mode: the files `next build` made, collected by
//! rust/tools/export-dashboard.mjs. The standalone guard runs first, so a page needs the dashboard
//! login exactly as before. Proof: rust/testkit/dashboard-diff.mjs.
//!
//! Every file is found once at the start; a request only looks its address up in that list, so no
//! address can reach a file outside the folder.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

/// The folder export-dashboard.mjs wrote. Unset: the server has no pages.
const DIR: &str = "NROUTER_DASHBOARD_DIR";
const VARY: &str =
    "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch";
const MAX_PARAM: usize = 200;

struct Page {
    html: PathBuf,
    rsc: PathBuf,
    segments: HashMap<String, PathBuf>,
}

struct Template {
    prefix: String,
    page: Page,
}

struct Dashboard {
    pages: HashMap<String, Page>,
    templates: Vec<Template>,
    assets: HashMap<String, PathBuf>,
    not_found: PathBuf,
    param: String,
}

fn assets(dir: &Path, address: &str, found: &mut HashMap<String, PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let address = format!("{address}/{name}");
        let kind = entry.file_type()?;
        if kind.is_dir() {
            assets(&entry.path(), &address, found)?;
        } else if kind.is_file() {
            found.insert(address, entry.path());
        }
    }
    Ok(())
}

impl Dashboard {
    fn open(dir: &Path) -> Result<Self, String> {
        let text = std::fs::read(dir.join("manifest.json")).map_err(|e| e.to_string())?;
        let manifest: Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
        let file = |value: &Value| {
            let name = value.as_str().ok_or("a page has no file")?;
            Ok::<_, String>(dir.join(name))
        };
        let page = |value: &Value| {
            let segments = value["segments"].as_object().into_iter().flatten();
            Ok::<_, String>(Page {
                html: file(&value["html"])?,
                rsc: file(&value["rsc"])?,
                segments: segments
                    .map(|(key, value)| Ok((key.clone(), file(value)?)))
                    .collect::<Result<_, String>>()?,
            })
        };
        let pages = manifest["pages"].as_object().ok_or("no pages")?;
        let templates = manifest["templates"].as_array().ok_or("no templates")?;
        let mut found = HashMap::new();
        assets(&dir.join("assets"), "", &mut found).map_err(|e| e.to_string())?;
        Ok(Self {
            pages: pages
                .iter()
                .map(|(route, value)| Ok((route.clone(), page(value)?)))
                .collect::<Result<_, String>>()?,
            templates: templates
                .iter()
                .map(|value| {
                    let prefix = value["prefix"].as_str().ok_or("a template has no prefix")?;
                    Ok(Template {
                        prefix: prefix.to_owned(),
                        page: page(value)?,
                    })
                })
                .collect::<Result<_, String>>()?,
            assets: found,
            not_found: file(&manifest["notFound"])?,
            param: manifest["param"].as_str().ok_or("no param")?.to_owned(),
        })
    }

    async fn answer(&self, path: &str, headers: &HeaderMap) -> Response {
        if path == "/" {
            let to = [(header::LOCATION, "/dashboard")];
            return (StatusCode::TEMPORARY_REDIRECT, to).into_response();
        }
        if let Some(file) = self.assets.get(&decoded(path)) {
            let cache = if path.starts_with("/_next/static/") {
                "public, max-age=31536000, immutable"
            } else {
                "public, max-age=0"
            };
            return send(StatusCode::OK, file, content_type(path), cache, None).await;
        }
        let route = path.strip_suffix('/').unwrap_or(path);
        if let Some(page) = self.pages.get(route) {
            return page.send(headers, None).await;
        }
        for template in &self.templates {
            let param = route.strip_prefix(&template.prefix);
            if let Some(param) = param.filter(|param| is_plain(param)) {
                return template
                    .page
                    .send(headers, Some((&self.param, param)))
                    .await;
            }
        }
        let html = "text/html; charset=utf-8";
        send(
            StatusCode::NOT_FOUND,
            &self.not_found,
            html,
            "no-cache",
            None,
        )
        .await
    }
}

/// `decodeURIComponent`, or the text itself when it is not valid: browsers ask for the code of a
/// page with a changing id as `%5Bid%5D`. The result is only looked up in the list of files.
pub(crate) fn decoded(path: &str) -> String {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let hex = |at: usize| {
            after
                .get(at)
                .and_then(|digit| char::from(*digit).to_digit(16))
        };
        match (byte, hex(0), hex(1)) {
            (b'%', Some(high), Some(low)) => {
                bytes.push((high * 16 + low) as u8);
                rest = &after[2..];
            }
            (b'%', ..) => return path.to_owned(),
            _ => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| path.to_owned())
}

/// The ids of providers, nodes and combos. Nothing here has a meaning in HTML or JSON, so the
/// value can stand in both as it is.
fn is_plain(param: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    !param.is_empty() && param.len() <= MAX_PARAM && param.chars().all(allowed)
}

impl Page {
    /// Next's router asks the page address for its data with the `rsc` header.
    async fn send(&self, headers: &HeaderMap, param: Option<(&str, &str)>) -> Response {
        let data = headers.get("rsc").is_some_and(|value| value == "1");
        let (file, kind) = match headers.get("next-router-segment-prefetch") {
            Some(segment) if data => {
                let segment = segment.to_str().ok();
                match segment.and_then(|segment| self.segments.get(segment)) {
                    Some(file) => (file, "text/x-component"),
                    // The router then loads the whole page when it is opened.
                    None => return StatusCode::NO_CONTENT.into_response(),
                }
            }
            _ if data => (&self.rsc, "text/x-component"),
            _ => (&self.html, "text/html; charset=utf-8"),
        };
        let mut answer = send(StatusCode::OK, file, kind, "no-cache", param).await;
        let vary = HeaderValue::from_static(VARY);
        answer.headers_mut().insert(header::VARY, vary);
        answer
    }
}

async fn send(
    status: StatusCode,
    file: &Path,
    kind: &'static str,
    cache: &'static str,
    param: Option<(&str, &str)>,
) -> Response {
    let mut body = match tokio::fs::read(file).await {
        Ok(body) => body,
        Err(error) => {
            eprintln!("[DASHBOARD] {}: {error}", file.display());
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    if let Some((placeholder, value)) = param {
        body = match String::from_utf8(body) {
            Ok(text) => text.replace(placeholder, value).into_bytes(),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
    }
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, cache),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (status, headers, body).into_response()
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "js" | "mjs" => "application/javascript; charset=UTF-8",
        "css" => "text/css; charset=UTF-8",
        "json" | "map" => "application/json; charset=UTF-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" | "md" => "text/plain; charset=UTF-8",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// The page or file of a request that no route took; `None` sends it on to the 501.
///
/// Not an `async fn` over `&Request`: a request body is not `Sync`, so the borrow must end before
/// the first await.
pub(crate) fn page(req: &Request) -> impl Future<Output = Option<Response>> + Send + use<> {
    let path = req.uri().path().to_owned();
    let method = req.method().clone();
    let headers = req.headers().clone();
    async move { find(&path, &method, &headers).await }
}

async fn find(path: &str, method: &Method, headers: &HeaderMap) -> Option<Response> {
    static DASHBOARD: OnceLock<Option<Dashboard>> = OnceLock::new();
    let is_api = [
        "/api",
        "/v1",
        "/v1beta",
        "/codex",
        "/responses",
        "/systemone",
    ]
    .iter()
    .any(|api| {
        path.strip_prefix(api)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    if is_api || ![Method::GET, Method::HEAD].contains(method) {
        return None;
    }
    let dashboard = DASHBOARD.get_or_init(|| {
        let dir = std::env::var_os(DIR).filter(|dir| !dir.is_empty())?;
        let opened = Dashboard::open(Path::new(&dir));
        opened
            .inspect_err(|error| eprintln!("[DASHBOARD] {DIR}: {error}"))
            .ok()
    });
    Some(dashboard.as_ref()?.answer(path, headers).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_decoded_once() {
        for (asked, name) in [
            ("/a/%5Bid%5D/page.js", "/a/[id]/page.js"),
            ("/a/%5bid%5d/page.js", "/a/[id]/page.js"),
            ("/a/(b)/c.js", "/a/(b)/c.js"),
            ("/%255B", "/%5B"),
            ("/%", "/%"),
            ("/%5", "/%5"),
            ("/%ff", "/%ff"),
        ] {
            assert_eq!(decoded(asked), name);
        }
    }

    #[test]
    fn only_plain_ids_go_into_a_page() {
        for id in ["glm", "openai-compatible-chat-1a2b", "a.b_c"] {
            assert!(is_plain(id), "{id}");
        }
        let long = "a".repeat(MAX_PARAM + 1);
        for id in ["", "a/b", "a\"b", "<b>", "%3Cb%3E", "a b", "é", "$&", &long] {
            assert!(!is_plain(id), "{id}");
        }
    }
}
