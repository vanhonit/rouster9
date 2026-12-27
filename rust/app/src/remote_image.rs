//! `fetchImageAsBase64` (open-sse/translator/concerns/image.js): downloads an image a client linked
//! to. The address comes from outside, so the request must never reach this machine or its network:
//! the name is resolved once, every address must be public, and the connection goes to the address
//! that was checked. No redirect is followed, the size is capped, and the bytes must be an image.
//!
//! Stricter than the original in two places: more reserved ranges are refused (`is_public`), and
//! nothing is fetched while the settings ask for an outbound proxy, because a proxy would resolve
//! the name again by itself.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::Url;

/// `MAX_IMAGE_BYTES` (open-sse/config/mediaConfig.js)
const MAX_BYTES: usize = 10 * 1024 * 1024;
/// A finished image of a provider, which the original downloads without a limit.
const MAX_RESULT_BYTES: usize = 64 * 1024 * 1024;
const RESULT_TIMEOUT: Duration = Duration::from_secs(60);
/// `BLOCKED_HOSTS`; the addresses of that list are refused by `is_public`.
const BLOCKED_NAMES: [&str; 2] = ["localhost", "metadata.google.internal"];

/// The image as a `data:` address, `None` for any refusal or failure.
pub async fn fetch(address: &str, timeout_ms: u64) -> Option<String> {
    if crate::outbound::is_applied() {
        return None;
    }
    let load = async {
        let url = parse(address)?;
        let target = resolve(&url).await?;
        fetch_from(url, target).await
    };
    tokio::time::timeout(Duration::from_millis(timeout_ms), load)
        .await
        .ok()
        .flatten()
}

/// `urlToBase64` (open-sse/handlers/imageProviders/_base.js): a finished image that a provider
/// answered as a link. The original asks any address; here the same guard applies.
pub async fn download(address: &str) -> Option<Vec<u8>> {
    if crate::outbound::is_applied() {
        return None;
    }
    let load = async {
        let url = parse(address)?;
        let target = resolve(&url).await?;
        read(url, target, MAX_RESULT_BYTES).await
    };
    tokio::time::timeout(RESULT_TIMEOUT, load)
        .await
        .ok()
        .flatten()
}

fn parse(address: &str) -> Option<Url> {
    if !address.starts_with("http://") && !address.starts_with("https://") {
        return None;
    }
    let url = Url::parse(address).ok()?;
    let host = url.host_str()?;
    // The original asks DNS for `[::1]` with its brackets, which never resolves.
    let refused = host.starts_with('[') || BLOCKED_NAMES.contains(&host);
    (!refused).then_some(url)
}

/// `resolvePinnedIps`: one address that is not public refuses the whole name.
async fn resolve(url: &Url) -> Option<SocketAddr> {
    let name = (url.host_str()?, url.port_or_known_default()?);
    let found: Vec<SocketAddr> = tokio::net::lookup_host(name).await.ok()?.collect();
    let public = found.iter().all(|address| is_public(address.ip()));
    if public { found.first().copied() } else { None }
}

/// The refusal of a text that is no address.
pub const INVALID: &str = "Invalid URL";
const INTERNAL: &str = "Blocked URL: internal host";
const RESOLVES_INTERNAL: &str = "Blocked URL: hostname resolves to an internal host";

/// An address on the public internet, and where its name leads.
pub struct Checked {
    url: Url,
    target: Option<SocketAddr>,
}

impl Checked {
    /// A client that connects to the checked address, whatever the name says by then. `None` when
    /// the name leads nowhere, or when an outbound proxy would resolve it again by itself.
    pub fn client(&self) -> Option<reqwest::Client> {
        if crate::outbound::is_applied() {
            return None;
        }
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve(self.url.host_str()?, self.target?)
            .build()
            .ok()
    }
}

/// `assertPublicUrlResolved` (src/shared/utils/ssrfGuard.js). A name that cannot be resolved passes,
/// as in the original: whoever asks for it fails by itself.
pub async fn check(address: &str) -> Result<Checked, &'static str> {
    let url = Url::parse(address).map_err(|_| INVALID)?;
    let host = url.host_str().unwrap_or_default().to_lowercase();
    let host = host.trim_end_matches('.');
    let names = ["localhost", "ip6-localhost", "ip6-loopback"];
    let ends = [".internal", ".local", ".localhost"];
    if names.contains(&host) || ends.iter().any(|end| host.ends_with(end)) {
        return Err(INTERNAL);
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = literal.parse::<IpAddr>() {
        let target = Some(SocketAddr::new(ip, port));
        return if is_public(ip) {
            Ok(Checked { url, target })
        } else {
            Err(INTERNAL)
        };
    }
    let found = tokio::net::lookup_host((host, port)).await;
    let found: Vec<SocketAddr> = found.map(Iterator::collect).unwrap_or_default();
    if !found.iter().all(|address| is_public(address.ip())) {
        return Err(RESOLVES_INTERNAL);
    }
    let target = found.first().copied();
    Ok(Checked { url, target })
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && (64..128).contains(&b);
    // Not in the original: protocol assignments, benchmarking, multicast and reserved.
    let special = (a, b, c) == (192, 0, 0) || (a == 198 && (b == 18 || b == 19)) || a >= 224;
    !(a == 0 || ip.is_loopback() || ip.is_private() || ip.is_link_local() || shared || special)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [first, second, ..] = ip.segments();
    // Only 2000::/3 is routed on the internet. 2002::/16 and 2001::/32 carry an IPv4 address
    // inside and can lead back to a private one.
    let global = first & 0xe000 == 0x2000;
    let tunnel = first == 0x2002 || (first, second) == (0x2001, 0);
    match ip.to_ipv4_mapped() {
        Some(inner) => is_public_v4(inner),
        None => global && !tunnel,
    }
}

async fn fetch_from(url: Url, target: SocketAddr) -> Option<String> {
    let bytes = read(url, target, MAX_BYTES).await?;
    let mime = image_mime(&bytes)?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

/// Connects to `target` whatever the name of `url` says by now.
async fn read(url: Url, target: SocketAddr, limit: usize) -> Option<Vec<u8>> {
    let host = url.host_str()?.to_owned();
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&host, target)
        .build()
        .ok()?;
    let request = client.get(url).header("accept", "*/*");
    let mut response = request.header("user-agent", "node").send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > limit {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

/// `detectImageMime`: the first bytes decide, never the server's `content-type`.
fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF8") {
        return Some("image/gif");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some("image/webp");
    }
    bytes.starts_with(b"BM").then_some("image/bmp")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;

    const PNG: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

    #[test]
    fn only_public_addresses_pass() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "127.9.9.9",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:7f00:1",
            "::7f00:1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:0:1::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "100.63.0.1",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.167.0.1",
            "198.17.0.1",
            "223.255.255.255",
            "::ffff:1.1.1.1",
            "2606:4700::1111",
            "2001:4860::8888",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn only_public_pages_pass_the_check() {
        for address in [
            "http://127.0.0.1/x",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://localhost./",
            "http://metadata.google.internal/",
            "http://printer.local/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://169.254.169.254/latest",
            "http://user@10.0.0.1/",
        ] {
            assert_eq!(check(address).await.err(), Some(INTERNAL), "{address}");
        }
        assert_eq!(check("not a url").await.err(), Some(INVALID));
        let public = check("https://1.1.1.1/x").await.ok().unwrap();
        assert_eq!(public.target, Some("1.1.1.1:443".parse().unwrap()));
    }

    #[tokio::test]
    async fn an_address_of_this_machine_is_never_asked() {
        let app = axum::Router::new().fallback(|| async { PNG.to_vec() });
        let port = serve(app).await.port();
        for host in [
            "127.0.0.1",
            "localhost",
            "LOCALHOST",
            "localhost.",
            "[::1]",
            "127.1",
            "2130706433",
            "0x7f.1",
            "0",
        ] {
            let address = format!("http://{host}:{port}/a.png");
            assert_eq!(fetch(&address, 5000).await, None, "{host}");
        }
        for address in [
            "",
            "ftp://1.1.1.1/a",
            "file:///etc/hosts",
            "http://",
            "HTTP://1.1.1.1/a",
        ] {
            assert!(parse(address).is_none(), "{address}");
        }
    }

    async fn serve(app: axum::Router) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        address
    }

    /// The name does not exist: an answer proves that the checked address was used.
    async fn load(target: SocketAddr, path: &str) -> Option<String> {
        let url = format!("http://pictures.invalid:{}{path}", target.port());
        fetch_from(Url::parse(&url).unwrap(), target).await
    }

    #[tokio::test]
    async fn only_a_direct_answer_with_an_image_of_a_fair_size_is_taken() {
        let sized = |size: usize| {
            let mut bytes = PNG.to_vec();
            bytes.resize(size, 0);
            bytes
        };
        let app = axum::Router::new()
            .route("/ok", get(|| async { PNG.to_vec() }))
            .route("/fits", get(move || async move { sized(MAX_BYTES) }))
            .route("/large", get(move || async move { sized(MAX_BYTES + 1) }))
            .route(
                "/page",
                get(|| async { ([("content-type", "image/png")], "<html>") }),
            )
            .route("/moved", get(|| async { Redirect::temporary("/ok") }))
            .route(
                "/gone",
                get(|| async { (StatusCode::NOT_FOUND, PNG.to_vec()).into_response() }),
            );
        let target = serve(app).await;
        let expected = "data:image/png;base64,iVBORw0KGgo=";
        assert_eq!(load(target, "/ok").await.as_deref(), Some(expected));
        assert!(load(target, "/fits").await.is_some());
        for path in ["/large", "/page", "/moved", "/gone"] {
            assert_eq!(load(target, path).await, None, "{path}");
        }
    }

    /// Needs the internet: `cargo test remote_image -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "downloads a public icon"]
    async fn a_public_image_is_downloaded() {
        let image = fetch(
            "https://github.githubassets.com/favicons/favicon.png",
            15_000,
        )
        .await;
        let image = image.expect("the icon");
        assert!(image.starts_with("data:image/png;base64,"));
        println!(
            "PUBLIC IMAGE {} {}",
            image.len(),
            &image[image.len() - 24..]
        );
    }

    #[test]
    fn the_first_bytes_name_the_type() {
        let webp = image_mime(b"RIFF\0\0\0\0WEBPVP8 ");
        assert_eq!(webp, Some("image/webp"));
        assert_eq!(image_mime(b"RIFF\0\0\0\0WAVEfmt "), None);
        assert_eq!(image_mime(b"RIFF"), None);
        assert_eq!(image_mime(b"GIF89a"), Some("image/gif"));
        assert_eq!(image_mime(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(image_mime(b"BM"), Some("image/bmp"));
        assert_eq!(image_mime(b""), None);
    }

    /// A provider's answer may name any address; `download` must not even connect to this machine.
    #[tokio::test]
    async fn a_result_on_this_machine_is_never_downloaded() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        for host in ["127.0.0.1", "localhost", "[::1]", "2130706433"] {
            assert_eq!(download(&format!("http://{host}:{port}/a.png")).await, None);
        }
        let wait = std::time::Duration::from_millis(100);
        assert!(tokio::time::timeout(wait, listener.accept()).await.is_err());
    }
}
