// B1 differential harness — dashboard guard decision core (ADR-029, frozen ref 4dc4d3d2).
//
//   node b1-guard-diff.mjs node <scratch-dir>    # seed DB, write spec, run original proxy()
//   node b1-guard-diff.mjs compare <scratch-dir> # byte-compare node vs rust results
//
// The Rust side is `cargo run -p nr-auth --example b1_guard_probe -- <scratch-dir> --state S<N>`
// invoked once per settings state (DATA_DIR env points at the state snapshot).
// Scratch layout: spec.json, S1..S6/data (DB+machine identity snapshots),
// node-results.json, rust-results-S<N>.json.
//
// Security: every key/token here is freshly generated fake data, never printed to stdout;
// keys live only in the seeded SQLite and tokens only in the scratch spec/results files.
import { mkdirSync, writeFileSync, readFileSync, cpSync, readdirSync } from "node:fs";
import { randomBytes } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const mode = process.argv[2];
const scratch = process.argv[3];

if (mode === "node") await runNodeSide(scratch);
else if (mode === "compare") compare(scratch);
else {
  console.error("usage: node b1-guard-diff.mjs node|compare <scratch-dir>");
  process.exit(2);
}

async function runNodeSide(scratchDir) {
  // ---- isolated environment BEFORE any app import (JWT secret is captured at module load)
  mkdirSync(scratchDir, { recursive: true });
  const home = path.join(scratchDir, "home");
  const dataDir = path.join(scratchDir, "base", "data");
  process.env.HOME = home;
  process.env.DATA_DIR = dataDir;
  const jwtSecret = randomBytes(24).toString("hex");
  process.env.JWT_SECRET = jwtSecret;
  delete process.env.NINEROUTER_PEER_TOKEN;
  process.env.NODE_ENV = "production";
  mkdirSync(path.join(dataDir, "auth"), { recursive: true });

  // ---- machine identity (fake values; the CLI token is derived from them on both sides)
  const rawMachineId = `b1-${randomBytes(8).toString("hex")}`;
  const cliSecret = `b1cli-${randomBytes(12).toString("hex")}`;
  writeFileSync(path.join(dataDir, "machine-id"), `${rawMachineId}\n`);
  writeFileSync(path.join(dataDir, "auth", "cli-secret"), `${cliSecret}\n`);

  // ---- original repos + guard under the d1/b1 loader hooks
  const imp = (p) => import(path.join(repo, p).replace(/^/, "file://"));
  const driver = await imp("src/lib/db/driver.js");
  const apiKeysRepo = await imp("src/lib/db/repos/apiKeysRepo.js");
  const settingsRepo = await imp("src/lib/db/repos/settingsRepo.js");
  const machineId = await imp("src/shared/utils/machineId.js");
  const guard = await imp("src/dashboardGuard.js");
  const { NextRequest } = await import("next/server");
  const jose = await import("jose");

  await driver.getAdapter(); // opens + migrates the isolated DB

  // ---- fake API keys through the ORIGINAL repo (valid, disabled, restricted)
  const machineIdForKeys = "b1-key-owner";
  const valid = await apiKeysRepo.createApiKey("b1-valid", machineIdForKeys);
  const disabled = await apiKeysRepo.createApiKey("b1-disabled", machineIdForKeys);
  const restricted = await apiKeysRepo.createApiKey("b1-restricted", machineIdForKeys);
  await apiKeysRepo.updateApiKey(disabled.id, { isActive: false });
  await apiKeysRepo.updateApiKey(restricted.id, {
    access: { restricted: true, allow: ["someone-else"] },
  });

  const cliToken = await machineId.getConsistentMachineId("9r-cli-auth");
  const key = new TextEncoder().encode(jwtSecret);
  const mint = async (iat, exp) =>
    new jose.SignJWT({ authenticated: true })
      .setProtectedHeader({ alg: "HS256" })
      .setIssuedAt(iat)
      .setExpirationTime(exp)
      .sign(key);
  const now = Math.floor(Date.now() / 1000);
  const jwtFresh = await mint(now - 60, now + 3600 * 12);
  const jwtExpired = await mint(now - 48 * 3600, now - 24 * 3600);
  const jwtWrongSecret = await new jose.SignJWT({ authenticated: true })
    .setProtectedHeader({ alg: "HS256" })
    .setIssuedAt(now - 60)
    .setExpirationTime(now + 3600)
    .sign(new TextEncoder().encode(`other-${jwtSecret}`));
  const cookie = (v) => `auth_token=${v}`;

  // ---- settings states (snapshot per state; the probe re-opens each snapshot copy)
  const STATES = {
    S1: {}, // defaults: requireLogin true, tunnelDashboardAccess true, no URLs
    S2: { requireLogin: false },
    S3: {
      requireLogin: true,
      tunnelDashboardAccess: false,
      tunnelUrl: "https://tunnel.example.com",
      tailscaleUrl: "http://ts.example.net:8080",
    },
    S4: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "https://tunnel.example.com",
      tailscaleUrl: "::bad::", // invalid tailscale URL: JS throws before the host compare
    },
    S5: {
      requireLogin: true,
      tunnelDashboardAccess: false,
      tunnelUrl: "https://tunnel.example.com",
      tailscaleUrl: "::bad::",
    },
    S6: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "not a url", // invalid tunnel URL: throws before tailscale is even parsed
      tailscaleUrl: "",
    },
    // S7..S11: WHATWG-vs-hand-parser parity states. `new URL` throws on an invalid port
    // (:abc), a bracket-mismatched IPv6 host, and a forbidden host code point (<) —
    // the throw escapes the try before any host compare — while a valid userinfo URL
    // parses down to its bare hostname for the compare.
    S7: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "http://tunnel.example.com:abc", // invalid port: throws
      tailscaleUrl: "",
    },
    S8: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "https://tunnel.example.com", // parsed fine
      tailscaleUrl: "http://ts.example.net:abc", // invalid port: throws second
    },
    S9: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "https://tunnel.example.com", // parsed fine
      tailscaleUrl: "http://[::1/dashboard", // bracket mismatch: throws
    },
    S10: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "http://tu<nner.example.com", // forbidden host code point: throws
      tailscaleUrl: "",
    },
    S11: {
      requireLogin: false,
      tunnelDashboardAccess: false,
      tunnelUrl: "http://tun-user:pw@tunnel.example.com:8443", // valid: hostname compare
      tailscaleUrl: "http://ts-user:pw@ts.example.net:8443", // valid: hostname compare
    },
  };
  // NOTE: the states loop moved below the matrix build — the original reads the LIVE base DB,
  // so each state must be patched, snapshotted, and immediately exercised.

  // ---- request matrix
  const B = "http://localhost:20128";
  const S = []; // {id, state, url, headers, node_env, peer_env}
  const add = (id, state, url, headers = {}, node_env = "production", peer_env = null) =>
    S.push({ id, state, url, headers, node_env, peer_env });

  // A. path tables, no auth, prod, no peer
  add("p01", "S1", `${B}/api/health`);
  add("p02", "S1", `${B}/api/health/deep`);
  add("p03", "S1", `${B}/api/healthz`);
  add("p04", "S1", `${B}/api/init`);
  add("p05", "S1", `${B}/api/locale`);
  add("p06", "S1", `${B}/api/auth/status`);
  add("p07", "S1", `${B}/api/auth/login`);
  add("p08", "S1", `${B}/api/auth/logout`);
  add("p09", "S1", `${B}/api/auth/oidc`);
  add("p10", "S1", `${B}/api/auth/saml`);
  add("p11", "S1", `${B}/api/version`);
  add("p12", "S1", `${B}/api/settings/require-login`);
  add("p13", "S1", `${B}/api/version/shutdown`); // always-protected runs before the public list
  add("p14", "S1", `${B}/api/shutdown`);
  add("p15", "S1", `${B}/api/settings/database`);
  add("p16", "S1", `${B}/api/settings/database-logs`); // startsWith prefix quirk
  add("p17", "S1", `${B}/api/oauth/cursor/auto-import`); // local-only runs before always-protected
  add("p18", "S1", `${B}/api/oauth/kiro/auto-import`);
  add("p19", "S1", `${B}/api/oauth/zed/auto-import`);
  add("p20", "S1", `${B}/api/oauth/minimax-code/lease`);
  add("p21", "S1", `${B}/api/oauth/minimax-code-global/lease`);
  add("p22", "S1", `${B}/api/mcp/list`);
  add("p23", "S1", `${B}/api/mcp`); // no trailing slash: deny-by-default, PROTECTED_API_PATHS dead
  add("p24", "S1", `${B}/api/mcpX`);
  add("p25", "S1", `${B}/api/keys`);
  add("p26", "S1", `${B}/api/settings`);
  add("p27", "S1", `${B}/api/`);
  add("p28", "S1", `${B}/api`); // bare /api escapes every branch
  add("p29", "S1", `${B}/api/unknown`);
  add("p30", "S1", `${B}/v1`);
  add("p31", "S1", `${B}/v1/models`);
  add("p32", "S1", `${B}/v1beta`);
  add("p33", "S1", `${B}/api/v1/chat/completions`);
  add("p34", "S1", `${B}/api/v1beta/models`);
  add("p35", "S1", `${B}/codex`);
  add("p36", "S1", `${B}/codex/responses`);
  add("p37", "S1", `${B}/responses`);
  add("p38", "S1", `${B}/v1x`); // not a prefix match
  add("p39", "S1", `${B}/V1/models`); // case-sensitive
  add("p40", "S1", `${B}/API/v1/models`);
  add("p41", "S1", `${B}/api/headroom/proxy`);
  add("p42", "S1", `${B}/api/headroom/start`);
  add("p43", "S1", `${B}/api/headroom/stop`);
  add("p44", "S1", `${B}/api/tunnel/enable`);
  add("p45", "S1", `${B}/api/tunnel/tailscale-check`);
  add("p46", "S1", `${B}/api/cli-tools/cowork-settings`);
  add("p47", "S1", `${B}/api/auth/reset-password`);
  add("p48", "S1", `${B}/api/cli-tools`);
  add("p49", "S1", `${B}/dashboard`);
  add("p50", "S1", `${B}/dashboard/login`);
  add("p51", "S1", `${B}/dashboardX`); // startsWith quirk
  add("p52", "S1", `${B}/dashboard?next=/x`);
  add("p53", "S1", `${B}/`);
  add("p54", "S1", `${B}/?x=1`); // query dropped in redirect location
  add("p55", "S1", `${B}/login`);
  add("p56", "S1", `${B}/favicon.ico`);
  add("p57", "S1", `${B}/unknown/path`);
  add("p58", "S1", `${B}/api/tunnel`);
  add("p59", "S1", `${B}/api/oauth`);

  // B. /v1 API-key matrix
  add("a01", "S1", `${B}/v1/models`);
  add("a02", "S1", `${B}/v1/models`, { authorization: `Bearer ${valid.key}` });
  add("a03", "S1", `${B}/v1/models`, { authorization: `Bearer ${disabled.key}` });
  add("a04", "S1", `${B}/v1/models`, { authorization: `Bearer ${restricted.key}` });
  add("a05", "S1", `${B}/v1/models`, { authorization: `Bearer sk-b1-unknown` });
  add("a06", "S1", `${B}/v1/models`, { "x-api-key": valid.key });
  add("a07", "S1", `${B}/v1/models`, { "x-goog-api-key": valid.key });
  add("a08", "S1", `${B}/v1/models?key=${valid.key}`);
  add("a09", "S1", `${B}/v1/models?key=&x=1`);
  add("a10", "S1", `${B}/v1/models?key=${disabled.key}`);
  add("a11", "S1", `${B}/v1/models`, { authorization: "Bearer ", "x-api-key": valid.key });
  add("a12", "S1", `${B}/v1/models`, { authorization: `bearer ${valid.key}` });
  add("a13", "S1", `${B}/v1/models`, { authorization: "Bearer", "x-api-key": valid.key });
  add("a14", "S1", `${B}/v1/models`, { "x-api-key": "" });
  add("a15", "S1", `${B}/v1/models`, { authorization: "Basic xxx" });
  add("a16", "S1", `${B}/v1/models`, { "x-9r-cli-token": cliToken });
  add("a17", "S1", `${B}/v1/models`, { "x-9r-cli-token": "b1-wrong-cli" });
  add("a18", "S1", `${B}/v1/models`, {
    authorization: `Bearer ${disabled.key}`,
    "x-api-key": valid.key,
  }); // first truthy source wins: Bearer disabled → 401
  add("a19", "S1", `${B}/v1/models?key=${valid.key}&key=${disabled.key}`); // first wins
  add("a20", "S1", `${B}/v1/models`, {
    "x-9r-cli-token": cliToken,
    authorization: `Bearer ${valid.key}`,
  });

  // C. isLocalRequest rules on /v1/models (no key)
  add("l01", "S1", `${B}/v1/models`, { host: "localhost:20128" }, "development");
  add("l02", "S1", `${B}/v1/models`, { host: "example.com" }, "development");
  add("l03", "S1", `${B}/v1/models`, {}, "development"); // no Host at all
  add("l04", "S1", `${B}/v1/models`, { host: "localhost", "x-9r-via-proxy": "" }, "development");
  add("l05", "S1", `${B}/v1/models`, { host: "localhost", "x-9r-via-proxy": "1" }, "development");
  add("l06", "S1", `${B}/v1/models`,
    { "x-9r-peer-token": "b1-peer-tok", "x-9r-real-ip": "127.0.0.1" }, "production", "b1-peer-tok");
  add("l07", "S1", `${B}/v1/models`,
    { "x-9r-peer-token": "b1-peer-tok", "x-9r-real-ip": "10.0.0.1" }, "production", "b1-peer-tok");
  add("l08", "S1", `${B}/v1/models`,
    { "x-9r-peer-token": "b1-peer-tok", "x-9r-real-ip": "::ffff:127.0.0.1" }, "production", "b1-peer-tok");
  add("l09", "S1", `${B}/v1/models`,
    { "x-9r-peer-token": "b1-wrong", "x-9r-real-ip": "127.0.0.1" }, "production", "b1-peer-tok");
  add("l10", "S1", `${B}/v1/models`, { "x-9r-peer-token": "b1-peer-tok" }, "production", "b1-peer-tok");
  add("l11", "S1", `${B}/v1/models`, { host: "localhost", origin: "http://127.0.0.1:5173" }, "development");
  add("l12", "S1", `${B}/v1/models`, { host: "localhost", origin: "https://evil.example.com" }, "development");
  add("l13", "S1", `${B}/v1/models`, { host: "localhost", origin: "not a url" }, "development");
  add("l14", "S1", `${B}/v1/models`, { host: "[::1]:20128" }, "development");
  add("l15", "S1", `${B}/v1/models`, { host: "::1" }, "development");
  add("l16", "S1", `${B}/v1/models`, { host: "::ffff:127.0.0.1:8080" }, "development"); // multi-colon quirk
  add("l17", "S1", `${B}/v1/models`, { host: "  localhost  " }, "development");
  add("l18", "S1", `${B}/v1/models`, { host: "LOCALHOST:3000" }, "development");

  // D. /api/* auth matrix (S1 unless stated)
  add("d01", "S1", `${B}/api/keys`);
  add("d02", "S1", `${B}/api/keys`, { cookie: cookie(jwtFresh) });
  add("d03", "S1", `${B}/api/keys`, { cookie: cookie(jwtExpired) });
  add("d04", "S1", `${B}/api/keys`, { cookie: "auth_token=garbage" });
  add("d05", "S1", `${B}/api/keys`, { cookie: cookie(jwtWrongSecret) });
  add("d06", "S1", `${B}/api/keys`, { cookie: `other=1; ${cookie(jwtFresh)}` });
  add("d07", "S1", `${B}/api/keys`, { cookie: `auth_token=; other=1` });
  add("d08", "S1", `${B}/api/keys`, { "x-9r-cli-token": cliToken });
  add("d09", "S1", `${B}/api/keys`, { authorization: `Bearer ${valid.key}` }); // API key must NOT unlock /api
  add("d10", "S2", `${B}/api/keys`); // requireLogin=false unlocks deny-by-default
  add("d11", "S2", `${B}/api/shutdown`); // always-protected stays locked
  add("d12", "S2", `${B}/api/mcp/list`, { host: "localhost:20128" }, "development"); // local + authenticated
  add("d13", "S1", `${B}/api/mcp/list`, { host: "localhost:20128" }, "development"); // local but unauthed
  add("d14", "S1", `${B}/api/settings/database`, { cookie: cookie(jwtFresh) });

  // E. dashboard matrix
  add("b01", "S1", `${B}/dashboard`);
  add("b02", "S1", `${B}/dashboard`, { cookie: cookie(jwtFresh) });
  add("b03", "S1", `${B}/dashboard`, { cookie: cookie(jwtExpired) });
  add("b04", "S1", `${B}/dashboard`, { cookie: "auth_token=garbage" });
  add("b05", "S2", `${B}/dashboard`); // requireLogin=false
  add("b06", "S2", `${B}/dashboard`, { cookie: cookie(jwtExpired) }); // short-circuit before JWT
  add("b07", "S3", `http://tunnel.example.com/dashboard`, { host: "tunnel.example.com" });
  add("b08", "S3", `http://tunnel.example.com:8080/dashboard`, { host: "TUNNEL.EXAMPLE.COM:8080" });
  add("b09", "S3", `http://ts.example.net/dashboard`, { host: "ts.example.net:9000" });
  add("b10", "S3", `${B}/dashboard`, { host: "localhost:20128", cookie: cookie(jwtFresh) });
  // block wins over a valid JWT (the tunnel check runs before the token check)
  add("b11", "S3", `http://tunnel.example.com/dashboard`, {
    host: "tunnel.example.com",
    cookie: cookie(jwtFresh),
  });
  add("b12", "S4", `http://tunnel.example.com/dashboard`, { host: "tunnel.example.com" }); // throw before compare
  // throw before compare, then requireLogin=true + valid JWT pass
  add("b13", "S5", `http://tunnel.example.com/dashboard`, {
    host: "tunnel.example.com",
    cookie: cookie(jwtFresh),
  });
  add("b14", "S6", `http://tunnel.example.com/dashboard`, { host: "tunnel.example.com" }); // invalid tunnel URL throws
  add("b15", "S1", `http://[::1]:20128/dashboard`); // IPv6 redirect base
  add("b16", "S1", `http://127.0.0.1:9/dashboard`);

  // F. root redirects
  add("r01", "S1", `http://[::1]:20128/?q=1`);
  add("r02", "S2", `${B}/`); // root redirects regardless of requireLogin

  // G. method dimension (proxy ignores method)
  add("m01", "S1", `${B}/v1/chat/completions`, { authorization: `Bearer ${valid.key}` }, "production", null, "POST");
  add("m02", "S1", `${B}/api/keys`, {}, "production", null, "DELETE");
  add("m03", "S1", `${B}/api/settings`, { cookie: cookie(jwtFresh) }, "production", null, "PUT");

  // H. local-only + CLI
  add("c01", "S1", `${B}/api/mcp/list`, { "x-9r-cli-token": cliToken });
  add("c02", "S1", `${B}/api/mcp/list`, { "x-9r-cli-token": "b1-wrong-cli" });
  add("c03", "S1", `${B}/api/oauth/cursor/auto-import`, { "x-9r-cli-token": cliToken });
  add("c04", "S1", `${B}/api/mcp/list`, { host: "localhost:20128", cookie: cookie(jwtFresh) }, "development");
  add("c05", "S1", `${B}/api/headroom/proxy`, { host: "localhost:20128", cookie: cookie(jwtExpired) }, "development");

  // I. WHATWG URL parity — Origin parsing in isLocalRequest (loopback Host + dev).
  // `new URL` throws on an invalid port -> catch -> NOT local (a hand parser would call
  // this loopback); uppercase host + default port parses to a loopback hostname; an
  // opaque-path URL yields the EMPTY hostname -> not loopback -> not local.
  add("l19", "S1", `${B}/v1/models`, { host: "localhost", origin: "http://localhost:abc" }, "development");
  add("l20", "S1", `${B}/v1/models`, { host: "localhost", origin: "http://LOCALHOST:80" }, "development");
  add("l21", "S1", `${B}/v1/models`, { host: "localhost", origin: "mailto:x@localhost" }, "development");

  // J. WHATWG URL parity — redirect location = new URL(target, request.url).toString():
  // the base host/scheme lowercase, a default port strips, path+query+frag drop.
  // u01-u05 redirect to /login (dashboard, S1 default login-required), u06-u10 to
  // /dashboard (root, S2). NOTE: no userinfo base here — NextRequest wraps undici's
  // Request, which THROWS on credential URLs ("Request cannot be constructed from a URL
  // that includes credentials"), so request.url can never carry userinfo in the real
  // middleware; the join's userinfo handling stays proven by the nr-auth unit test.
  add("u01", "S1", `http://LOCALHOST:20128/dashboard`); // uppercase base host lowercases
  add("u02", "S1", `http://localhost:80/dashboard`); // default port strips
  add("u03", "S1", `http://LOCALHOST/dashboard`); // uppercase + default port
  add("u04", "S1", `HTTP://LOCALHOST:20128/dashboard`); // scheme+host uppercase -> lowercase
  add("u05", "S1", `http://localhost:20128/dashboard/deep/er?next=%2Fx&tab=1#frag`); // path+query+frag drop
  add("u06", "S2", `http://LOCALHOST:20128/`); // root -> /dashboard, uppercase host
  add("u07", "S2", `http://localhost:80/`); // root -> /dashboard, default port strips
  add("u08", "S2", `HTTP://localhost:20128/?q=1`); // root -> /dashboard, uppercase scheme
  add("u09", "S2", `http://localhost:20128/?next=%2Fx#frag`); // root -> /dashboard, query+frag drop
  add("u10", "S2", `http://LOCALHOST/`); // root -> /dashboard, uppercase + no port

  // K. WHATWG URL parity — tunnel/tailscale URL parsing over states S7..S11. A bad URL
  // throws out of the try BEFORE the host compare (no redirect even on a matching host);
  // a valid userinfo+port URL compares by its bare hostname.
  add("t01", "S7", `${B}/dashboard`, { host: "tunnel.example.com" }); // invalid-port tunnelUrl: throw beats the match
  add("t02", "S8", `${B}/dashboard`, { host: "tunnel.example.com" }); // valid tunnel match blocked by bad tailscale parse
  add("t03", "S9", `${B}/dashboard`, { host: "tunnel.example.com" }); // bracket-mismatch IPv6 tailscaleUrl: throw
  add("t04", "S10", `${B}/dashboard`, { host: "tunner.example.com" }); // forbidden host char tunnelUrl: throw
  add("t05", "S11", `${B}/dashboard`, { host: "tunnel.example.com" }); // userinfo+port: hostname matches -> redirect
  add("t06", "S11", `${B}/dashboard`, { host: "tunnel.example.com:8443" }); // host port stripped before compare
  add("t07", "S11", `${B}/dashboard`, { host: "ts.example.net:8443" }); // tailscale hostname matches -> redirect
  add("t08", "S11", `${B}/dashboard`, { host: "tunnel.example.com:1234" }); // wire port is irrelevant

  // add() has no method param in the record — fold it into the spec entry.
  const METHODS = { m01: "POST", m02: "DELETE", m03: "PUT" };
  for (const s of S) s.method = METHODS[s.id] ?? "GET";

  // ---- per settings state: patch, snapshot for the Rust probe, then run its scenarios
  const records = [];
  for (const [stateId, patch] of Object.entries(STATES)) {
    await settingsRepo.updateSettings(patch);
    const dest = path.join(scratchDir, stateId, "data");
    mkdirSync(path.dirname(dest), { recursive: true });
    cpSync(dataDir, dest, { recursive: true });
    for (const sc of S.filter((x) => x.state === stateId)) {
      process.env.NODE_ENV = sc.node_env;
      if (sc.peer_env) process.env.NINEROUTER_PEER_TOKEN = sc.peer_env;
      else delete process.env.NINEROUTER_PEER_TOKEN;
      const req = new NextRequest(sc.url, { method: sc.method, headers: sc.headers });
      // NextURL rewrites the request url (e.g. hosts 127.0.0.1 / [::1] -> "localhost"); the
      // guard sees the rewritten form, so the probe must judge the same input string.
      sc.url_effective = req.url;
      const res = await guard.proxy(req);
      const rec = { id: sc.id };
      const body = await res.text();
      const location = res.headers.get("location");
      if (body !== "") rec.body = body;
      rec.kind =
        location !== null && res.status >= 300 && res.status < 400
          ? "redirect"
          : body !== ""
            ? "json"
            : "next";
      if (rec.kind === "redirect") rec.location = location;
      rec.status = res.status;
      records.push(rec);
    }
  }
  if (process.env.NINEROUTER_PEER_TOKEN) delete process.env.NINEROUTER_PEER_TOKEN;

  // ---- spec for the Rust probe (fake identity material only)
  const spec = {
    jwt_secret: jwtSecret,
    cli_token: cliToken,
    peer_token: "b1-peer-tok",
    scenarios: S,
  };
  writeFileSync(path.join(scratchDir, "spec.json"), `${JSON.stringify(spec)}\n`);
  writeFileSync(path.join(scratchDir, "node-results.json"), `${JSON.stringify(records)}\n`);
  console.log(`B1 node side done: ${records.length} scenarios over ${Object.keys(STATES).length} states`);
}

function readRecords(p) {
  return JSON.parse(readFileSync(p, "utf8"));
}

function compare(scratchDir) {
  const nodeRaw = readFileSync(path.join(scratchDir, "node-results.json"), "utf8");
  const rustPaths = readdirSync(scratchDir)
    .filter((f) => f.startsWith("rust-results-") && f.endsWith(".json"))
    .sort()
    .map((f) => path.join(scratchDir, f));
  if (rustPaths.length === 0) {
    console.log("B1 VERDICT: NO RUST RESULTS (run the probe for every state first)");
    process.exit(1);
  }
  const rustRaw = rustPaths
    .map((p) => readRecords(p))
    .flat()
    .sort((a, b) => String(a.id).localeCompare(String(b.id)));
  const nodeRecords = JSON.parse(nodeRaw).sort((a, b) => String(a.id).localeCompare(String(b.id)));
  // Canonical byte form: sorted by id, compact JSON, fixed property order rebuilt.
  const canonRec = (r) => {
    const o = {};
    if ("body" in r) o.body = r.body;
    o.id = r.id;
    o.kind = r.kind;
    if ("location" in r) o.location = r.location;
    o.status = r.status;
    return o;
  };
  const rustCanon = rustRecords(rustPaths)
    .sort((a, b) => String(a.id).localeCompare(String(b.id)))
    .map(canonRec);
  const nodeCanon = nodeRecords
    .sort((a, b) => String(a.id).localeCompare(String(b.id)))
    .map(canonRec);
  const rustText = JSON.stringify(rustCanon);
  const nodeText = JSON.stringify(nodeCanon);
  if (rustText === nodeText) {
    console.log(`B1 VERDICT: PASS byte-identical over ${nodeRecords.length} scenarios`);
    return;
  }
  console.log(`B1 VERDICT: FAIL byte mismatch (node ${nodeText.length}B vs rust ${rustText.length}B)`);
  const nodeMap = new Map(nodeCanon.map((r) => [r.id, r]));
  const rustMap = new Map(rustCanon.map((r) => [r.id, r]));
  let shown = 0;
  for (const [id, n] of nodeMap) {
    const r = rustMap.get(id);
    if (r && JSON.stringify(n) === JSON.stringify(r)) continue;
    console.log(`MISMATCH ${id}\n  node: ${JSON.stringify(n)}\n  rust: ${JSON.stringify(r ?? "<missing>")}`);
    if (++shown >= 10) break;
  }
  process.exitCode = 1;
}

// Keep compare() working without the ESM/CJS require mix: collect records from files.
function rustRecords(paths) {
  const out = [];
  for (const p of paths) {
    for (const r of readRecords(p)) out.push(r);
  }
  return out;
}
