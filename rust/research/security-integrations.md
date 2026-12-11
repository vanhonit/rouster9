# Rust auth/security replacements for 9router
Written 2026-12-10 by research subagent, reviewed by architect

## Scope

**First lift:** standard gateway/auth behavior: JWT and cookies, API-key compatibility, bcrypt, stable machine identity, Axum/Tower middleware, and controlled SOCKS proxying.

**Feature-gated extras:** SAML dashboard SSO, MITM certificate interception, AWS profile/SSO credential loading, and AWS request signing. Do not make these prerequisites for the gateway.

## Repo facts (verified by reading the code)

- **Client IP:** `custom-server.js:52-75` trusts forwarding headers only when the TCP peer is loopback. It deletes client-supplied `x-9r-real-ip`, `x-forwarded-for`, `x-9r-via-proxy`, and `x-9r-peer-token`, then stamps `x-9r-real-ip`; it stamps `x-9r-via-proxy=1` when forwarding headers were present. `x-9r-peer-token` is a per-process 24-random-byte hex value (`custom-server.js:13-14`). The wrapper downgrades h2c upgrades to HTTP/1.1 (`custom-server.js:79-125`). A Rust front door must preserve this trust boundary and token behavior; never accept arbitrary `X-Forwarded-For`.
- **SAML:** dashboard SSO login only. `src/lib/auth/saml.js:27-29,90-103` uses `samlEntryPoint`, `samlIssuer`, and `samlCert`, with callback `/api/auth/saml/acs`; routes under `src/app/api/auth/saml/{start,acs,metadata,test}`. OIDC SSO also exists: `src/lib/db/repos/settingsRepo.js:31-40` defines `oidc*` and SAML settings.
- **JWT secret persistence:** verified. `src/lib/auth/dashboardSession.js:12-24` first uses `JWT_SECRET`; otherwise it reads `${DATA_DIR}/jwt-secret`, and if absent generates 32 random bytes as hex and writes the file with mode `0600`. The secret therefore persists when the environment variable is absent.

## First-lift recommendations

### JWT, cookies, Axum/Tower

Use `jsonwebtoken 12.0.0` for explicit HS256 JWT compatibility and `axum-jwt-auth 0.8.0` when its typed Axum extractors fit. The latter documents local RSA/HMAC validation, remote JWKS caching/refresh, bearer extraction, and custom cookie extractors ([jsonwebtoken](https://docs.rs/crate/jsonwebtoken/12.0.0), [axum-jwt-auth](https://docs.rs/crate/axum-jwt-auth/0.8.0)). Configure an allowed algorithm, expiration, issuer, audience, and required claims explicitly; do not let token headers choose the verification algorithm. Preserve the current `auth_token`, 24-hour expiry, `HttpOnly`, `SameSite=Lax`, `Path=/`, and conditional `Secure` behavior from `dashboardSession.js:61-69`.

Use `tower-cookies 0.11.0` or the `cookie` primitives directly for Tower/Axum cookie parsing and `Set-Cookie` output ([tower-cookies](https://docs.rs/crate/tower-cookies/0.11.0)). Keep API-key authentication separate from dashboard JWT sessions. A custom Tower layer or extractor should preserve existing authentication precedence and error behavior.

### Passwords

Use `bcrypt 0.19.3` for hash verification ([bcrypt](https://docs.rs/crate/bcrypt/0.19.3)). Preserve the configured cost and test the Node-compatible hash format. Bcrypt implementations commonly truncate passwords after 72 bytes; decide explicitly whether to preserve that behavior or reject longer inputs. Never place passwords in fixtures, logs, or reports.

### Machine identity

Use `machine-uid 0.6.0` as the native-ID source ([machine-uid](https://docs.rs/crate/machine-uid/0.6.0)). Feed it through the existing application salt/derivation rather than treating a raw machine ID as a secret. Handle missing IDs, cloned images, containers, OS reinstalls, and identifier changes. Preserve an existing persisted identity when possible; `mac_address` is only a weaker, changeable fallback and is not recommended as the primary identity.

### SOCKS

Use `reqwest 0.13.5` with its SOCKS support for ordinary outbound calls ([reqwest](https://docs.rs/crate/reqwest/0.13.5), [reqwest::Proxy](https://docs.rs/reqwest/0.13.5/reqwest/struct.Proxy.html)). Use `socks5h` when DNS must resolve remotely; preserve this distinction to avoid DNS leakage. Do not let request data select arbitrary proxy destinations or bypass SSRF controls. Disable or explicitly configure ambient system proxy variables rather than inheriting them unintentionally. Use `tokio-socks` only when a lower-level stream is required ([tokio-socks](https://docs.rs/tokio-socks/latest/tokio_socks/tcp/socks5/struct.Socks5Stream.html)).

## Feature-gated extras

### SAML (`@node-saml/node-saml` replacement)

Prefer evaluating `saml-rs 0.8.0`; it documents SP-initiated and IdP-initiated browser SSO, metadata, replay policy, Single Logout, and a pluggable crypto-provider API ([saml-rs](https://docs.rs/crate/saml-rs/0.8.0), [crypto providers](https://docs.rs/crate/saml-rs/0.8.0/docs/crypto-providers.md)). The docs state a pure-Rust/no-xmlsec design, but treat that claim as **unverified for this lift**: check the crypto-provider feature list and signature coverage before approval. The docs also warn it is pre-1.0 and has had no external security audit.

`Samael 0.0.22` is an alternative SAML2 crate ([samael](https://docs.rs/crate/samael/0.0.22)); evaluate its native XML-security/build requirements and protocol coverage before choosing it. Compatibility tests must cover ACS, issuer, audience, destination, recipient, clock skew, signed assertions, `InResponseTo`, replay cache, metadata trust, attribute-to-email mapping, and the existing callback/metadata endpoints. Do not carry forward the current `validateInResponseTo: "never"` behavior without an explicit security decision.

### MITM certificates (`node-forge` replacement)

Keep MITM out of the first lift. For explicit interception only, use `rcgen 0.14.12` for CA/per-host X.509 generation and `hudsucker 0.25.0` for an HTTP/S interception proxy ([rcgen](https://docs.rs/crate/rcgen/0.14.12), [hudsucker](https://docs.rs/crate/hudsucker/0.25.0)). Persist the CA key with restrictive permissions, require explicit opt-in and trust installation, scope hosts, and preserve upstream certificate verification. Never intercept credentials by default. `rustls` documents that normal certificate verification cannot simply be disabled ([rustls](https://docs.rs/rustls/latest/rustls/)).

### AWS profiles, SSO, and signing

Keep AWS integration feature-gated. Use `aws-config 1.14.0` for the official environment/shared-profile/web-identity/container/IMDS credential chain and profile/SSO loading ([aws-config](https://docs.rs/crate/aws-config/1.14.0), [profile provider](https://docs.rs/aws-config/latest/aws_config/profile/struct.ProfileFileCredentialsProvider.html)). Use `aws-sigv4 1.7.0` for SigV4 signing rather than reimplementing canonicalization ([aws-sigv4](https://docs.rs/crate/aws-sigv4/1.7.0)).

Preserve profile precedence and refresh behavior. Test isolated `AWS_PROFILE`, config/credentials paths, static profiles, assume-role profiles, SSO profiles, expired SSO cache, missing profiles, and region resolution. Never emit access keys, secret keys, session tokens, SSO tokens, or credentials in reports or fixtures; review IMDS access and SSRF boundaries explicitly.

## Verification status

Read in primary docs: `jsonwebtoken 12.0.0` algorithms/validation; `axum-jwt-auth 0.8.0` local and JWKS validation plus cookie extractors; `saml-rs 0.8.0` SSO modes, metadata trust, replay policy, security checks, and crypto-provider documentation; `aws-config 1.14.0` package overview. The cited docs for bcrypt, machine-uid, reqwest, tokio-socks, tower-cookies, rcgen, hudsucker, rustls, aws-sigv4, sqlx, and samael were not opened in this review; links are retained as primary-source verification targets. No crate source was modified.
