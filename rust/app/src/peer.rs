use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::OnceLock;

use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PeerContext {
    pub tcp_peer: SocketAddr,
    pub effective_client_ip: String,
    pub via_proxy: bool,
}

pub(crate) fn is_loopback_text(value: &str) -> bool {
    matches!(value, "127.0.0.1" | "::1" | "::ffff:127.0.0.1")
}

fn is_loopback_ip(value: &str) -> bool {
    is_loopback_text(value)
        || value.parse::<IpAddr>().is_ok_and(|ip| {
            ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == IpAddr::V6(Ipv6Addr::LOCALHOST)
        })
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name)?.to_str().ok().map(str::to_owned)
}

fn first_forwarded(value: &str) -> Option<&str> {
    value
        .split(',')
        .next()
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// route.js 216-218: another 9router is reading our model list. It only asks for less work, so
/// it may come from a client; without it two gateways would read each other's list forever.
pub(crate) const INTERNAL_MODELS_FETCH_HEADER: &str = "x-9r-internal-models-fetch";

fn is_peer_header(name: &str) -> bool {
    name.starts_with("x-9r-") && ![INTERNAL_MODELS_FETCH_HEADER, PASSWORD_HEADER].contains(&name)
}

/// The password of a backup. It claims nothing: the route checks it like a login.
const PASSWORD_HEADER: &str = "x-9r-password";

fn strip_peer_headers(headers: &mut HeaderMap) {
    headers.remove("x-forwarded-for");
    headers.remove("x-real-ip");
    let names: Vec<HeaderName> = headers
        .keys()
        .filter(|name| is_peer_header(name.as_str()))
        .cloned()
        .collect();
    for name in names {
        headers.remove(name);
    }
}

pub(crate) fn normalize(headers: &mut HeaderMap, peer: SocketAddr) -> PeerContext {
    let forwarded = header_text(headers, "x-forwarded-for");
    let real = header_text(headers, "x-real-ip");
    // Presence, not the converted text: a forwarding header whose value is not valid
    // visible ASCII (`to_str` fails) is still a proxy tell the client DID send. Dropping
    // the marker with the unreadable value would let a proxy hop pass for a direct peer,
    // so the marker follows the header, the trusted IP text only follows a readable one.
    let via_proxy = headers.contains_key("x-forwarded-for") || headers.contains_key("x-real-ip");
    let socket_ip = peer.ip().to_string();
    let effective_client_ip = if is_loopback_text(&socket_ip) {
        real.as_deref()
            .filter(|value| !value.is_empty())
            .or_else(|| forwarded.as_deref().and_then(first_forwarded))
            .unwrap_or(&socket_ip)
            .to_owned()
    } else {
        socket_ip
    };
    strip_peer_headers(headers);
    PeerContext {
        tcp_peer: peer,
        effective_client_ip,
        via_proxy,
    }
}

pub(crate) async fn normalize_request(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    let context = normalize(request.headers_mut(), peer);
    request.extensions_mut().insert(context);
    next.run(request).await
}

/// custom-server.js:12: a per-process proof token from the operating system RNG.
pub(crate) fn generated_peer_token() -> &'static str {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| {
        let mut bytes = [0u8; 24];
        // INFALLIBLE: without OS randomness the server cannot safely create a trust proof.
        getrandom::fill(&mut bytes).expect("secure random bytes");
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    })
}

pub(crate) fn stamp<B>(request: &mut Request<B>) {
    strip_peer_headers(request.headers_mut());
    let Some(context) = request.extensions().get::<PeerContext>().cloned() else {
        return;
    };
    let effective = HeaderValue::try_from(context.effective_client_ip.as_str());
    let token = HeaderValue::try_from(generated_peer_token());
    if let (Ok(effective), Ok(token)) = (effective, token) {
        request.headers_mut().insert("x-9r-real-ip", effective);
        request.headers_mut().insert("x-9r-peer-token", token);
    }
    if context.via_proxy {
        request
            .headers_mut()
            .insert("x-9r-via-proxy", HeaderValue::from_static("1"));
    }
}

pub(crate) fn should_inject_fallback(context: &PeerContext) -> bool {
    !is_loopback_ip(&context.effective_client_ip) || context.via_proxy
}

pub(crate) fn is_sensitive_forwarding_header(name: &HeaderName) -> bool {
    matches!(name.as_str(), "x-forwarded-for" | "x-real-ip") || is_peer_header(name.as_str())
}

pub(crate) fn fallback_ip_header(context: &PeerContext) -> Option<HeaderValue> {
    should_inject_fallback(context)
        .then(|| HeaderValue::try_from(context.effective_client_ip.as_str()).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::Request as HttpRequest;
    use axum::routing::any;
    use axum::{Router, middleware};
    use tower::ServiceExt;

    fn peer(text: &str) -> SocketAddr {
        if text.contains(':') {
            format!("[{text}]:1234").parse().unwrap()
        } else {
            format!("{text}:1234").parse().unwrap()
        }
    }

    fn headers(values: &[(&str, &str)]) -> HeaderMap {
        let mut result = HeaderMap::new();
        for (name, value) in values {
            result.insert(
                (*name).parse::<HeaderName>().unwrap(),
                (*value).parse::<HeaderValue>().unwrap(),
            );
        }
        result
    }

    #[test]
    fn remote_peer_ignores_forged_forwarding_and_proof() {
        let mut headers = headers(&[
            ("x-forwarded-for", "198.51.100.2, 198.51.100.3"),
            ("x-real-ip", "198.51.100.4"),
            ("x-9r-real-ip", "forged"),
            ("x-9r-peer-token", "secret"),
            ("x-9r-via-proxy", "true"),
        ]);
        let context = normalize(&mut headers, peer("203.0.113.8"));
        assert_eq!(context.effective_client_ip, "203.0.113.8");
        assert!(context.via_proxy);
        assert!(headers.is_empty());
    }

    #[test]
    fn loopback_uses_first_forwarded_value() {
        let mut headers = headers(&[("x-forwarded-for", "198.51.100.2, 198.51.100.3")]);
        let context = normalize(&mut headers, peer("127.0.0.1"));
        assert_eq!(context.effective_client_ip, "198.51.100.2");
        assert!(context.via_proxy);
        assert!(headers.is_empty());
    }

    #[test]
    fn loopback_real_ip_wins() {
        let mut headers = headers(&[
            ("x-forwarded-for", "198.51.100.2"),
            ("x-real-ip", "198.51.100.9"),
        ]);
        let context = normalize(&mut headers, peer("::1"));
        assert_eq!(context.effective_client_ip, "198.51.100.9");
        assert!(context.via_proxy);
    }

    #[test]
    fn direct_loopback_has_no_proxy_marker() {
        let mut headers = HeaderMap::new();
        let context = normalize(&mut headers, peer("127.0.0.1"));
        assert_eq!(context.effective_client_ip, "127.0.0.1");
        assert!(!context.via_proxy);
        assert!(!should_inject_fallback(&context));
    }

    #[test]
    fn mapped_loopback_trusts_forwarding() {
        let mut headers = headers(&[("x-forwarded-for", "198.51.100.7")]);
        let context = normalize(&mut headers, peer("::ffff:127.0.0.1"));
        assert_eq!(context.effective_client_ip, "198.51.100.7");
        assert!(context.via_proxy);
    }

    #[test]
    fn non_text_forwarding_value_still_marks_the_proxy_hop() {
        // obs-text bytes fail `to_str`, so the value can never be trusted as an IP — but
        // the header is present, and a proxy hop must not pass for a direct peer just
        // because its XFF view is unreadable.
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("x-forwarded-for"),
            HeaderValue::from_bytes(&b"198.51.100.2\xff"[..]).unwrap(),
        );
        let context = normalize(&mut headers, peer("127.0.0.1"));
        assert!(context.via_proxy);
        assert_eq!(context.effective_client_ip, "127.0.0.1");
        assert!(should_inject_fallback(&context));
        assert!(headers.is_empty());
    }

    #[test]
    fn fallback_injection_decision() {
        let direct = PeerContext {
            tcp_peer: peer("127.0.0.1"),
            effective_client_ip: "127.0.0.1".into(),
            via_proxy: false,
        };
        let remote = PeerContext {
            tcp_peer: peer("203.0.113.8"),
            effective_client_ip: "203.0.113.8".into(),
            via_proxy: false,
        };
        let reverse = PeerContext {
            tcp_peer: peer("127.0.0.1"),
            effective_client_ip: "127.0.0.1".into(),
            via_proxy: true,
        };
        assert!(!should_inject_fallback(&direct));
        assert!(should_inject_fallback(&remote));
        assert!(should_inject_fallback(&reverse));
    }

    #[tokio::test]
    async fn middleware_route_normalizes_and_stamps_peer_headers() {
        async fn inspect(mut request: Request) -> Response {
            stamp(&mut request);
            let context = request.extensions().get::<PeerContext>().cloned().unwrap();
            let token = request
                .headers()
                .get("x-9r-peer-token")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            let body = format!(
                "token={token};xff={};real={};ip={};via={}",
                request.headers().contains_key("x-forwarded-for"),
                request.headers().contains_key("x-real-ip"),
                context.effective_client_ip,
                request
                    .headers()
                    .get("x-9r-via-proxy")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default(),
            );
            Response::new(axum::body::Body::from(body))
        }

        let app = Router::new()
            .route("/probe", any(inspect))
            .fallback(|| async { "fallback" })
            .layer(middleware::from_fn_with_state((), normalize_request));
        let mut request = HttpRequest::builder()
            .uri("/probe")
            .header("x-9r-peer-token", "forged-token")
            .header("x-forwarded-for", "198.51.100.7, 198.51.100.8")
            .body(axum::body::Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(peer("127.0.0.1")));

        let response = app.oneshot(request).await.unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        let token = body
            .strip_prefix("token=")
            .and_then(|value| value.split(';').next())
            .unwrap();
        assert_ne!(token, "forged-token");
        assert_eq!(token, generated_peer_token());
        assert!(body.contains("xff=false;real=false;ip=198.51.100.7;via=1"));
    }

    #[test]
    fn token_is_lowercase_hex_and_not_client_controlled() {
        let token = generated_peer_token();
        assert_eq!(token.len(), 48);
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        let mut request = Request::new(());
        request.headers_mut().extend(headers(&[
            ("x-9r-peer-token", "client"),
            ("x-real-ip", "forged"),
            ("x-forwarded-for", "forged"),
            ("x-9r-via-proxy", "true"),
        ]));
        request.extensions_mut().insert(PeerContext {
            tcp_peer: peer("127.0.0.1"),
            effective_client_ip: "127.0.0.1".into(),
            via_proxy: false,
        });
        stamp(&mut request);
        assert_ne!(request.headers()["x-9r-peer-token"], "client");
        assert_eq!(request.headers()["x-9r-real-ip"], "127.0.0.1");
        assert!(!request.headers().contains_key("x-real-ip"));
        assert!(!request.headers().contains_key("x-forwarded-for"));
        assert!(!request.headers().contains_key("x-9r-via-proxy"));
    }
}
