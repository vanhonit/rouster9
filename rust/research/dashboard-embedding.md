# Static React/Next dashboard in one Rust executable
Written 2026-12-10 by research subagent, reviewed by architect

## Recommendation

Build the UI with Next.js `output: "export"`, then embed `out/` in a Rust executable with `rust-embed`. Move API, authentication, OAuth callbacks, proxying, SSE, and request-dependent behavior to Axum. Next static export emits HTML/CSS/JavaScript/assets for a static file server and does not provide a Node runtime. [Next static exports](https://nextjs.org/docs/app/guides/static-exports)

## Repo facts (verified 2026-12-10)

- There are 28 pages and 211 non-API JavaScript files under `src/app` + `src/shared`; 146 start with `use client`.
- Pages/layouts without `use client`: `src/app/layout.js`, `src/app/page.js`, `src/app/(dashboard)/layout.js`, and pages `token-saver`, `pxpipe`, dashboard root `page`, `basic-chat`, `mitm`, `cli-tools/[toolId]`, `cli-tools`, `endpoint`, `console-log`, and `quota`.
- `src/app/layout.js` imports `Inter` from `next/font/google`, `GoogleAnalytics` from `@next/third-parties/google`, `material-symbols` CSS, `ThemeProvider`, `@/lib/network/initOutboundProxy`, `@/shared/services/bootstrap`, and `initConsoleLogCapture`. Its server-side side effects must move to Rust or an explicit client-safe initialization boundary.
- `src/app/page.js` calls `redirect('/dashboard')`. `src/app/(dashboard)/dashboard/page.js` awaits `getMachineId()` on the server and passes it to a client component.
- `src/app/(dashboard)/dashboard/console-log/page.js` declares `dynamic = "force-dynamic"`.
- Dashboard dynamic segments are `[id]`, `[kind]`, and `[toolId]`.
- `next.config.mjs` uses `output: "standalone"`, not export, and rewrites `/v1/v1/:path*`, `/v1/v1`, `/codex/:path*`, `/responses`, `/systemone`, `/v1beta/:path*`, `/v1beta`, `/v1/:path*`, and `/v1` to `/api/...` destinations.
- 24 files under `src/app/api` carry `use server`, but they are API route handlers, not ordinary server-action modules.
- Server-action/import check: no non-API page/component imports a server action from those files. One related cross-boundary import exists at `src/shared/services/quotaAutoPing.js:11`, importing `refreshAndUpdateCredentials` from `@/app/api/usage/[connectionId]/route.js`; this is an API route-handler helper import, not a server action import. It must still be extracted to a shared server module before the Next tree is removed.

## Next.js export limitations and conversion work

- App Router Server Components are supported when they run at build time; dynamic server functions such as `cookies()`, `headers()`, or request-dependent data are not. Convert those pages to static shells plus client fetches to Axum. [Server Components](https://nextjs.org/docs/app/guides/static-exports#server-components)
- Route Handlers in export mode produce static responses only; only `GET` is supported, and handlers should be explicitly `dynamic = 'force-static'`. Request-dependent handlers cannot be exported. [Route Handlers](https://nextjs.org/docs/app/guides/static-exports#route-handlers)
- Unsupported export features include dynamic routes with `dynamicParams: true`, dynamic routes without `generateStaticParams()`, Request-dependent Route Handlers, cookies, rewrites, redirects, headers, Proxy, ISR, default image optimization, Draft Mode, Server Actions, and Intercepting Routes. [Unsupported features](https://nextjs.org/docs/app/guides/static-exports#unsupported-features)
- Add `generateStaticParams()` only where the complete `[id]`, `[kind]`, or `[toolId]` set is known at build time. Otherwise use a stable exported shell and client-side `useParams()`/API loading, or redesign the URL. [Dynamic routes](https://nextjs.org/docs/app/api-reference/file-conventions/dynamic-routes)
- Replace the root redirect with a static page or an Axum redirect. Next redirects are unsupported in export mode.
- `src/proxy.js` performs authentication, cookie/session handling, and account proxying. Next Proxy is unsupported by static export; reimplement these decisions and proxy paths in Axum. [Proxy](https://nextjs.org/docs/app/api-reference/file-conventions/proxy)
- Replace the `next.config.mjs` rewrites and all dynamic API handlers with Axum routes. Keep `/api`, `/v1`, OAuth callbacks, SSE, uploads, and provider proxies outside the static fallback.
- `next/font/google` is export-compatible: Google CSS and font files are downloaded at build time and self-hosted. Make the build network/cache reproducible. [Font Module](https://nextjs.org/docs/app/api-reference/components/font)

## Build and Rust embedding

1. Create an export-specific UI target with `output: "export"`; retain `images.unoptimized: true` unless a custom static image loader is supplied.
2. Exclude API route handlers and server-only pages from that target, or make the build prove every remaining server component is static.
3. Run `next build`, inspect `out/`, and fail CI if expected HTML/assets are missing or Next reports a dynamic-server-feature error.

`rust-embed` derives an `Embed` implementation for a directory. Release builds embed file data/metadata; debug builds read from the filesystem unless `debug-embed` is enabled. `get()` returns an `EmbeddedFile`; `iter()` exposes relative paths. [rust-embed](https://docs.rs/rust-embed/latest/rust_embed/), [RustEmbed](https://docs.rs/rust-embed/latest/rust_embed/trait.RustEmbed.html), [Embed derive](https://docs.rs/rust-embed/latest/rust_embed/derive.Embed.html)

```rust
#[derive(rust_embed::Embed)]
#[folder = "dashboard/out/"]
struct DashboardAssets;
```

## Axum serving, SPA fallback, and cache

Register dynamic backend routes before the embedded asset fallback:

```text
Axum API/auth/proxy/SSE routes
        ↓
exact embedded asset, path.html, or path/index.html
        ↓
index.html only for browser navigation fallback
        ↓
404
```

The embedded handler should normalize paths and reject traversal, backslashes, NULs, and invalid UTF-8; infer MIME types; support `GET`/`HEAD`; return `404` for missing assets; and never let API methods receive `index.html`. Use a small handler over `DashboardAssets::get` (or an adapter); `ServeDir` is filesystem-backed, though its documented directory, extension, fallback, and compression behavior is a useful model. [Axum Router](https://docs.rs/axum/latest/axum/routing/struct.Router.html), [ServeDir](https://docs.rs/tower-http/latest/tower_http/services/struct.ServeDir.html)

- Hashed `/_next/static/**`: `Cache-Control: public, max-age=31536000, immutable`.
- HTML, `404.html`, and SPA fallback: `Cache-Control: no-cache` or short revalidation.
- Preserve conditional-request validators where implemented; set correct MIME and length headers.
- If serving precompressed variants, implement `Vary: Accept-Encoding`; ServeDir documents gzip/Brotli/Deflate/Zstd lookup.
- Never apply SPA fallback to `/api`, `/v1`, OAuth, proxy, or SSE paths.

## Compatibility test plan

1. Clean export build; enumerate `out/` routes/assets and verify no Node runtime is needed after build.
2. Request `/`, `/dashboard`, every static page, generated dynamic URL, direct deep links, trailing-slash variants, query strings, missing assets, and `404`.
3. Load the release binary in a browser; hard-refresh every page; verify chunks, CSS, fonts, icons, client navigation, back/forward, and dynamic URLs.
4. Verify `/api/*`, `/v1/*`, OAuth, SSE, and proxy requests reach Axum; unknown API paths return API `404`, never HTML.
5. Test authentication, expired/forged cookies, authorization on every endpoint, CSRF-sensitive mutations, CORS, cache isolation, and path traversal encodings.
6. Test MIME types, `GET`/`HEAD`, conditional requests, cache headers, optional compression, and byte equality between `out/` and embedded responses.
7. Run without Node.js and verify UI, API, auth, SSE, OAuth callback, and proxy flows.

## Acceptance criteria

The migration is complete when export build succeeds, all dynamic parameters are accounted for, no request-time Next feature remains in the exported tree, Axum owns every dynamic/API/security path, embedded responses have correct fallback/cache behavior, and the route compatibility matrix passes.

## Verification status

**Opened and read:** Next static-export guide; Next Proxy file-convention reference; Next dynamic-route reference; Next font reference; rust-embed crate, `RustEmbed` trait, and derive-macro docs; Axum `Router` docs; tower-http `ServeDir` docs. The claims above about export support/limitations, Server Components, static Route Handlers, dynamic parameters, Proxy support, font self-hosting, embedding behavior, routing fallbacks, path safety, directory index/extension fallback, and compression options come from those pages.

**Not opened:** Next authentication/data-security guidance, image-loader reference, Server Actions reference, Next self-hosting/deployment guide, Axum response/header/cache APIs, tower-http cache/compression middleware docs, and a Rust embedded-asset backend implementation. Those require implementation-specific review before coding.
