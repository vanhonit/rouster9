# Rust TLS impersonation and browser-provider research
Written 2026-12-10 by research subagent, reviewed by architect

**Decision:** First lift is HTTP-only with `reqwest` as the only transport; `tls-impersonate` (`wreq`) and `browser` are optional Cargo features behind internal transport/browser-session traits, off by default.

## Repo facts

The app already has a shared **Obscura** engine: a lightweight Rust headless browser speaking CDP, approximately 30 MB resident, driven through Playwright’s `chromium.connectOverCDP`; `open-sse/services/browserPool.js` uses it as an alternative to a full Chromium process. **Obscura is a candidate engine for the future `browser` feature.** The affected code is out of the first lift (user decision Q5). ([`open-sse/services/obscura.js:1-6`](../../open-sse/services/obscura.js#L1-L6), [`open-sse/services/browserPool.js`](../../open-sse/services/browserPool.js))

## HTTP and TLS options

`reqwest 0.13.5` is an asynchronous higher-level HTTP client requiring Tokio; its documented capabilities include JSON, forms, multipart, redirects, proxies, TLS, cookies, and reusable-client connection pooling. ([docs.rs reqwest 0.13.5](https://docs.rs/reqwest/0.13.5/reqwest/))

`wreq 0.16.5` is a reqwest-like client for high-fidelity protocol matching with configurable TLS, JA3/JA4 and HTTP/2 capabilities, BoringSSL HTTPS, cookies, redirects, proxies, Tower middleware, WebSocket upgrade, and certificate stores. ([docs.rs wreq 0.16.5](https://docs.rs/wreq/0.16.5/wreq/))

The upstream wreq project says browser fingerprints cannot reliably be reproduced from JA3/JA4 strings alone; TLS extensions and HTTP/2 settings must be configured together. ([wreq upstream README](https://github.com/0x676e67/wreq#behavior))

The stable wreq line is `0.16.5`, while the maximum published version is `6.0.0-rc.31`; that jump is an API-churn signal, so isolate wreq behind the trait and pin the selected release. ([wreq releases](https://github.com/0x676e67/wreq/releases), [docs.rs wreq 0.16.5](https://docs.rs/wreq/0.16.5/wreq/))

Wreq’s BoringSSL path adds native build and link requirements; its upstream build notes describe CMake, Perl, pkg-config, libclang, and toolchain requirements, and warn about conflicts when BoringSSL is linked with `openssl-sys`. ([wreq upstream build notes](https://github.com/0x676e67/wreq#building))

**Recommendation:** keep `reqwest` as the default portable transport and expose owned request/response data through an internal trait; implement wreq only under `tls-impersonate`, without leaking either client’s response or error types. ([docs.rs reqwest 0.13.5](https://docs.rs/reqwest/0.13.5/reqwest/), [docs.rs wreq 0.16.5](https://docs.rs/wreq/0.16.5/wreq/))

## Browser-driven providers

`chromiumoxide 0.9.1` provides an asynchronous high-level API to launch or connect to Chrome/Chromium over CDP. Its example launches a browser, continuously polls the handler, creates a page, performs page actions, waits for navigation, and closes the browser. ([docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/), [upstream README](https://github.com/mattsse/chromiumoxide))

The CDP handler must be continuously driven for commands and events to progress; the browser session therefore needs explicit handler-task ownership and shutdown. ([docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/))

Chromiumoxide’s generated CDP code is approximately 60,000 lines before procedural-macro expansion, so compilation can be substantial. ([docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/))

The browser trait should own the process or remote CDP connection, handler task, isolated context, page limits, navigation deadlines, credential redaction, and cancellation cleanup. These are design requirements derived from the launch/connect and handler lifecycle documented by chromiumoxide. ([docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/))

Browser providers require a separately managed Chrome/Chromium runtime or remote CDP endpoint; they are not a drop-in replacement for an HTTP client. ([upstream chromiumoxide README](https://github.com/mattsse/chromiumoxide))

Treat browser navigation and redirects as SSRF-sensitive, bound browsers/pages/output, and keep credentials out of URLs, screenshots, CDP logs, and tracing fields. These are security controls for the proposed adapter, not claims about chromiumoxide behavior. ([docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/))

## SSE, cancellation, and backpressure

`axum 0.8.9`’s `Sse::new` accepts a `Send + 'static` event stream, and `keep_alive` is optional and disabled by default. ([docs.rs axum 0.8.9 Sse](https://docs.rs/axum/0.8.9/axum/response/struct.Sse.html))

Use a bounded Tokio channel between an upstream reader and the SSE stream: bounded channels wait when full and therefore provide backpressure. ([Tokio 1.54.1 mpsc](https://docs.rs/tokio/1.54.1/tokio/sync/mpsc/))

`tokio::select!` returns when the first matching branch completes and cancels the remaining branches; use it for upstream reads, client cancellation, and deadlines. ([Tokio 1.54.1 select](https://docs.rs/tokio/1.54.1/tokio/macro.select.html))

Tokio documents that cancelling `Sender::send` can drop the message; use `reserve`/`Permit` when a race must not lose an event. ([Tokio 1.54.1 Sender](https://docs.rs/tokio/1.54.1/tokio/sync/mpsc/struct.Sender.html))

`tower-http 0.7.1` supplies HTTP-specific middleware, including tracing, compression, timeout, request validation, and concurrency-related layers through feature flags. ([docs.rs tower-http 0.7.1](https://docs.rs/tower-http/0.7.1/tower_http/))

Use separate time-to-first-byte and stream-lifetime deadlines; dropping the upstream body and browser session on downstream disconnect must be tested. The deadline split and cleanup are implementation requirements around the documented stream and cancellation behavior. ([docs.rs axum 0.8.9 Sse](https://docs.rs/axum/0.8.9/axum/response/struct.Sse.html), [Tokio 1.54.1 select](https://docs.rs/tokio/1.54.1/tokio/macro.select.html))

## Platform and build implications

The default feature set should build without BoringSSL or Chrome; `tls-impersonate` adds native TLS build/link work, while `browser` adds CDP, browser-runtime, and generated-code costs. ([wreq upstream build notes](https://github.com/0x676e67/wreq#building), [docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/))

CI should exercise every supported target with the default build, the `tls-impersonate` build, and the `browser` build separately; verify the selected Chrome executable or remote CDP endpoint in browser CI. This is a release-gate recommendation based on the native and external-runtime requirements above. ([wreq upstream build notes](https://github.com/0x676e67/wreq#building), [upstream chromiumoxide README](https://github.com/mattsse/chromiumoxide))

## Test cases

- Compare reqwest and wreq adapter status, headers, body, errors, redirects, proxying, cookies, compression, HTTP/2, and WebSocket behavior. ([docs.rs reqwest 0.13.5](https://docs.rs/reqwest/0.13.5/reqwest/), [docs.rs wreq 0.16.5](https://docs.rs/wreq/0.16.5/wreq/))
- Confirm the default build excludes wreq and BoringSSL; compile `tls-impersonate` on each supported target and verify a controlled fingerprint endpoint. ([wreq upstream build notes](https://github.com/0x676e67/wreq#building), [wreq upstream README](https://github.com/0x676e67/wreq#behavior))
- Exercise SSE backpressure, client disconnect before headers and mid-stream, upstream EOF/error, malformed events, and deadline cancellation. ([docs.rs axum 0.8.9 Sse](https://docs.rs/axum/0.8.9/axum/response/struct.Sse.html), [Tokio 1.54.1 mpsc](https://docs.rs/tokio/1.54.1/tokio/sync/mpsc/), [Tokio 1.54.1 select](https://docs.rs/tokio/1.54.1/tokio/macro.select.html))
- Launch and connect chromiumoxide, verify handler progress, browser crash, CDP disconnect, page timeout, context isolation, bounded concurrency, and shutdown cleanup. ([docs.rs chromiumoxide 0.9.1](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/))
- Test navigation policy against disallowed schemes, loopback, private/link-local, metadata-service, and redirected destinations. This is an adapter security test, not a chromiumoxide guarantee. ([upstream chromiumoxide README](https://github.com/mattsse/chromiumoxide))

## Verification status

Opened and checked the cited primary docs for wreq, reqwest, chromiumoxide, axum SSE, Tokio `select!`/mpsc, tower-http, and both upstream repositories; the claims above are limited to those pages. ([docs.rs wreq](https://docs.rs/wreq/0.16.5/wreq/), [docs.rs reqwest](https://docs.rs/reqwest/0.13.5/reqwest/), [docs.rs chromiumoxide](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/), [docs.rs axum](https://docs.rs/axum/0.8.9/axum/response/struct.Sse.html), [docs.rs Tokio](https://docs.rs/tokio/1.54.1/tokio/macro.select.html), [docs.rs tower-http](https://docs.rs/tower-http/0.7.1/tower_http/))

Not opened: the crates.io API response, `wreq-util`, `async-tungstenite`, BoringSSL documentation, Playwright documentation, the full Obscura implementation beyond `open-sse/services/obscura.js:1-6`, and provider-specific browser workflows; no claims about those sources are made here. ([`open-sse/services/obscura.js:1-6`](../../open-sse/services/obscura.js#L1-L6))

## Primary URLs

- [wreq docs.rs](https://docs.rs/wreq/0.16.5/wreq/)
- [wreq upstream](https://github.com/0x676e67/wreq)
- [reqwest docs.rs](https://docs.rs/reqwest/0.13.5/reqwest/)
- [chromiumoxide docs.rs](https://docs.rs/chromiumoxide/0.9.1/chromiumoxide/)
- [chromiumoxide upstream](https://github.com/mattsse/chromiumoxide)
- [axum SSE docs.rs](https://docs.rs/axum/0.8.9/axum/response/struct.Sse.html)
- [Tokio select docs.rs](https://docs.rs/tokio/1.54.1/tokio/macro.select.html)
- [Tokio mpsc docs.rs](https://docs.rs/tokio/1.54.1/tokio/sync/mpsc/)
- [tower-http docs.rs](https://docs.rs/tower-http/0.7.1/tower_http/)
