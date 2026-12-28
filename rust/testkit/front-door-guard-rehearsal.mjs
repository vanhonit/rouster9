// Real-HTTP regression rehearsal for the hybrid chat front door's locality guard
// (units/nr_chat_handler.rs `handle` -> `chat_local` -> fallback to the original).
//
// CONTRACT UNDER TEST (the remote-auth bypass closure): for production Rust chat routes
// (all POST and OPTIONS on /v1/chat/completions, /v1/messages, /v1/responses) only a
// verified local PeerContext — the front door's own peer proof, no proxy marker, loopback
// effective client IP, loopback Origin URL (dashboardGuard.js:127-139 semantics) — is
// admitted into Rust. Everything else falls back to the Node original BEFORE any body
// parse or Rust response, so the original's middleware owns remote auth (401
// `{"error":"API key required for remote API access"}`) and the mock upstream is never
// called. The guard must also fail closed on Origins it cannot read: a duplicate Origin
// (loopback first, hostile second) and a non-text Origin value (obs-text, `to_str`
// fails) are both rejected — `guard_headers` skipping the malformed value or keeping only
// the first would let a hostile shape pass for an absent or loopback Origin.
//
// PROOF SHAPE: every remote negative probe runs while `requireApiKey` is explicitly
// FALSE — the settings state where the original's handler would NOT stop a keyless
// request, so only the locality guard stands between a misclassified remote request and
// the mock upstream. The keyless local control must therefore REACH Rust and the mock
// (200 SSE, upstream call), which proves both directions at once: local admission works
// without a key, and any guard misfire on a remote probe would show up as an extra mock
// call. mockCalls must be exactly 2: one for the keyless control, one for the keyed
// legitimate request. A legitimate local request still streams from Rust. No new remote
// Rust coverage is enabled; ADR-051 stays.
//
// SANDBOX ONLY: the front door is started through front-door-launcher.mjs (fresh HOME and
// DATA_DIR under rust/testkit/.scratch/front-door, the test secrets, NR_RUST_CHAT=1),
// never against the real installation. Loopback ports only: 20234 is the front door under
// test (20231 record, 20232 launcher default, 20233 stream rehearsal), 20245 is this
// script's own mock — never 20127/20128. Node stdlib only, fake credentials, no git.
import { spawn, spawnSync } from "node:child_process";
import http from "node:http";
import net from "node:net";
import process from "node:process";

const root = "/Users/honnguyen/Workspace/9router";
const launcher = `${root}/rust/testkit/front-door-launcher.mjs`;
// heavy.sh builds with CARGO_TARGET_DIR=rust/target; the launcher's own default
// (rust/app/target/debug/record-launcher) is a stale pre-guard binary.
const binary = process.env.FRONT_DOOR_BINARY || `${root}/rust/target/debug/rouster9`;
const port = 20234;
const mockPort = 20245;
const base = `http://127.0.0.1:${port}`;
const password = "TEST-PASSWORD-ONLY";
const remoteBody = { error: "API key required for remote API access" };

let launcherChild = null;
let doorLog = "";
let mockCalls = 0;
const checks = {};
const errors = [];

function check(name, ok, detail) {
  checks[name] = ok ? "pass" : "fail";
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) errors.push(name);
}

async function assertPortFree(candidate, label) {
  const free = await new Promise(resolve => {
    const probe = net.createServer();
    probe.once("error", () => resolve(false));
    probe.listen(candidate, "127.0.0.1", () => probe.close(() => resolve(true)));
  });
  if (!free) {
    console.error(`guard-rehearsal: ${label} port ${candidate} is already in use; stop that listener by its literal pid first — this script only runs its own sandbox`);
    process.exit(2);
  }
}

function startMock() {
  const server = http.createServer((request, response) => {
    if (request.method === "GET" && request.url === "/health") {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ ok: true }));
      return;
    }
    mockCalls += 1;
    console.log(`MOCK-CALL ${mockCalls} ${request.method} ${request.url}`);
    response.writeHead(200, {
      "content-type": "text/event-stream",
      "cache-control": "no-cache",
      connection: "keep-alive",
    });
    for (let index = 1; index <= 5; index += 1) {
      response.write(`data: ${JSON.stringify({
        id: "chatcmpl_mock",
        object: "chat.completion.chunk",
        model: "guard-model",
        choices: [{ index: 0, delta: { content: `chunk-${index}` }, finish_reason: null }],
      })}\n\n`);
    }
    response.write(`data: ${JSON.stringify({
      id: "chatcmpl_mock",
      object: "chat.completion.chunk",
      model: "guard-model",
      choices: [],
      usage: { prompt_tokens: 3, completion_tokens: 5, total_tokens: 8 },
    })}\n\n`);
    response.write("data: [DONE]\n\n");
    response.end();
  });
  return new Promise(resolve => server.listen(mockPort, "127.0.0.1", () => resolve(server)));
}

async function waitHealth(timeout = 20000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (launcherChild.exitCode !== null) {
      throw new Error(`front-door-launcher exited early with code ${launcherChild.exitCode}: ${doorLog.slice(-800)}`);
    }
    try {
      const response = await fetch(`${base}/api/health`);
      if (response.ok) return;
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw new Error("front door did not become ready");
}

async function api(path, options = {}) {
  const response = await fetch(base + path, {
    ...options,
    headers: { "content-type": "application/json", ...(options.headers || {}) },
  });
  const text = await response.text();
  let body;
  try { body = JSON.parse(text); } catch { body = text; }
  return { response, text, body };
}

async function seed() {
  const login = await api("/api/auth/login", { method: "POST", body: JSON.stringify({ password }) });
  const cookie = login.response.headers.get("set-cookie")?.split(";")[0] || "";
  if (login.response.status !== 200 || !cookie) throw new Error(`login failed: ${login.response.status} ${login.text}`);
  const auth = { cookie };
  // Explicit FALSE, not the template default: every remote negative probe below runs
  // while the original's handler would NOT stop a keyless request. If the Rust guard
  // misclassified any of them, nothing else would prevent the mock upstream call — the
  // mock-call count at the end is the closure's second witness. (Seeding true here, as
  // an earlier rehearsal did, would let the remote probes pass through the middleware's
  // key enforcement even if the guard itself had admitted them into Rust.)
  const settings = await api("/api/settings", {
    method: "PATCH",
    headers: auth,
    body: JSON.stringify({ requireApiKey: false }),
  });
  if (settings.response.status >= 300) throw new Error(`settings seed failed: ${settings.response.status} ${settings.text}`);
  // A prefix unique to this rehearsal: the seed template already owns "mock" (it points
  // at the launcher's 20240 mock), and alias resolution must land on THIS script's mock.
  const node = await api("/api/provider-nodes", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({
      name: "TEST Guard Mock OpenAI",
      prefix: "guardmock",
      apiType: "chat",
      baseUrl: `http://127.0.0.1:${mockPort}/v1`,
      type: "openai-compatible",
    }),
  });
  if (node.response.status >= 300) throw new Error(`provider-nodes seed failed: ${node.response.status} ${node.text}`);
  const connection = await api("/api/providers", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({
      provider: node.body.node.id,
      name: "TEST Guard Mock Key",
      apiKey: "sk-test-guard-only",
      defaultModel: "guard-model",
    }),
  });
  if (connection.response.status >= 300) throw new Error(`providers seed failed: ${connection.response.status} ${connection.text}`);
  const model = await api("/api/models/custom", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({ providerAlias: "guardmock", id: "guard-model", name: "TEST Guard Model" }),
  });
  if (model.response.status >= 300) throw new Error(`models seed failed: ${model.response.status} ${model.text}`);
  const gateway = await api("/api/keys", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({ name: "TEST Guard Rehearsal Key" }),
  });
  if (gateway.response.status >= 300 || !gateway.body.key) throw new Error(`gateway key seed failed: ${gateway.response.status} ${gateway.text}`);
  return gateway.body.key;
}

const validBody = JSON.stringify({
  model: "guardmock/guard-model",
  stream: false,
  messages: [{ role: "user", content: "guard rehearsal" }],
});

async function post(path, { headers = {}, body = validBody, method = "POST" } = {}) {
  const response = await fetch(base + path, { method, headers: { "content-type": "application/json", ...headers }, body });
  const text = await response.text();
  let parsed;
  try { parsed = JSON.parse(text); } catch { parsed = null; }
  return { status: response.status, text, parsed };
}

// Raw HTTP/1.1 over a socket: fetch cannot send a duplicate header or an obs-text header
// value (undici validates/merges), but those are exactly the hostile shapes the guard
// must fail closed on. Loopback only. No client half-close: the front door drops a
// half-closed connection instead of answering it, so the frame is written with the
// socket kept open and the response resolved after a quiet period.
function rawPost(headerLines, bodyText = validBody) {
  return new Promise((resolve, reject) => {
    const raw = Buffer.from(
      [
        "POST /v1/chat/completions HTTP/1.1",
        `Host: 127.0.0.1:${port}`,
        "Connection: close",
        "Content-Type: application/json",
        ...headerLines,
        `Content-Length: ${Buffer.byteLength(bodyText)}`,
      ].join("\r\n") + "\r\n\r\n" + bodyText,
      "latin1",
    );
    const socket = net.connect(port, "127.0.0.1");
    const chunks = [];
    let quiet = null;
    // The front door answers chunked: strip the `size\r\n…\r\n` framing before parsing.
    const dechunk = body => {
      let out = "";
      let rest = body;
      for (;;) {
        const lineEnd = rest.indexOf("\r\n");
        if (lineEnd < 0) return out;
        const size = parseInt(rest.slice(0, lineEnd).split(";")[0], 16);
        if (!Number.isFinite(size) || rest.length < lineEnd + 2 + size) return out;
        out += rest.slice(lineEnd + 2, lineEnd + 2 + size);
        rest = rest.slice(lineEnd + 2 + size + 2);
        if (size === 0) return out;
      }
    };
    const finish = () => {
      clearTimeout(timer);
      clearInterval(quiet);
      const text = Buffer.concat(chunks).toString("latin1");
      const split = text.indexOf("\r\n\r\n");
      const head = split >= 0 ? text.slice(0, split).toLowerCase() : "";
      const framed = split >= 0 ? text.slice(split + 4) : text;
      const rawBody = head.includes("transfer-encoding: chunked") ? dechunk(framed) : framed;
      const status = Number((text.match(/^HTTP\/1\.[01] (\d{3})/) || [])[1] || 0);
      let parsed;
      try { parsed = JSON.parse(rawBody); } catch { parsed = null; }
      socket.destroy();
      resolve({ status, text: rawBody, parsed });
    };
    const timer = setTimeout(() => {
      socket.destroy();
      reject(new Error("raw request timed out"));
    }, 10000);
    // Small 401 answers arrive in one or two segments: resolve 400ms after the last
    // byte once a response head is present.
    socket.on("error", error => {
      clearTimeout(timer);
      clearInterval(quiet);
      reject(error);
    });
    socket.on("data", data => {
      chunks.push(data);
      clearTimeout(quiet);
      const text = Buffer.concat(chunks).toString("latin1");
      if (text.includes("\r\n\r\n")) {
        quiet = setTimeout(finish, 400);
      }
    });
    socket.on("close", () => {
      if (chunks.length > 0 && !quiet) finish();
    });
    socket.on("connect", () => socket.write(raw));
  });
}

function isRemoteDenied(result, name) {
  const bodyMatch = result.parsed !== null
    && result.parsed.error === remoteBody.error
    && Object.keys(result.parsed).length === 1;
  check(
    name,
    result.status === 401 && bodyMatch,
    `status=${result.status} body=${result.text.slice(0, 120)}`,
  );
}

async function main() {
  await assertPortFree(port, "front door");
  await assertPortFree(mockPort, "mock upstream");
  const mockServer = await startMock();

  // The ONLY sanctioned way to start the front door under test: the isolated launcher
  // (fresh HOME/DATA_DIR under the testkit scratch, the test secrets, NR_RUST_CHAT=1).
  launcherChild = spawn(process.execPath, [launcher], {
    env: { ...process.env, PORT: String(port), NR_RUST_CHAT: "1", FRONT_DOOR_BINARY: binary },
    stdio: ["ignore", "pipe", "pipe"],
  });
  launcherChild.stdout.on("data", data => { doorLog += data; });
  launcherChild.stderr.on("data", data => { doorLog += data; });
  try {
    await waitHealth();
    const gatewayKey = await seed();

    // All remote negative probes below run with requireApiKey=false (seeded above).
    // Expected answer for every one of them: the original's middleware 401 — and NOT a
    // single mock call, even though the handler behind the middleware would serve a
    // keyless request in this settings state.

    // 1. Remote peer via a client-supplied forwarding hop, keyless: the front door's
    //    normalize marks via-proxy, the guard defers before parsing, and the original's
    //    middleware answers — never the Rust seams.
    isRemoteDenied(
      await post("/v1/chat/completions", { headers: { "x-forwarded-for": "203.0.113.9" } }),
      "remoteXffKeyless",
    );

    // 2. Loopback socket, hostile Origin URL: dashboardGuard.js:127-139 semantics — a
    //    non-loopback Origin makes the request remote even on a loopback socket.
    isRemoteDenied(
      await post("/v1/chat/completions", { headers: { origin: "https://evil.example" } }),
      "hostileOriginKeyless",
    );

    // 3. Duplicate Origin, loopback first, hostile second — the masking shape a raw
    //    HTTP/1.1 client controls. The Rust guard must reject the duplicate outright
    //    (guard_headers keeps only the first value), so the original answers 401.
    isRemoteDenied(
      await rawPost([`Origin: http://127.0.0.1:${port}`, "Origin: https://evil.example"]),
      "duplicateOriginKeyless",
    );

    // 4. Non-text Origin (obs-text byte): to_str fails, so the guard must fail closed
    //    instead of reading it as "no Origin". The forwarding hop keeps the original's
    //    classification deterministic (Node re-parses raw bytes Node-side).
    isRemoteDenied(
      await rawPost([
        "Origin: http://127.0.0.1:5173/\xFF",
        "X-Forwarded-For: 203.0.113.9",
      ]),
      "nonAsciiOriginKeyless",
    );

    // 5. Forged front-door proof on a request that carries a remote tell: the forged
    //    x-9r-* stamps are stripped/overridden by the front door, the proxy marker wins,
    //    and the original still answers 401.
    isRemoteDenied(
      await post("/v1/chat/completions", {
        headers: {
          "x-9r-peer-token": "0".repeat(48),
          "x-9r-real-ip": "127.0.0.1",
          "x-forwarded-for": "203.0.113.9",
        },
      }),
      "forgedProofRemote",
    );

    // 6. Malformed JSON from a remote-classified peer: the guard fires before the body
    //    parse, so the Rust 400 never fires and the middleware answers pre-parse.
    isRemoteDenied(
      await post("/v1/chat/completions", {
        headers: { "x-forwarded-for": "203.0.113.9" },
        body: "not json {",
      }),
      "malformedRemote",
    );

    // 7. OPTIONS preflight from a remote-classified peer: no permissive Rust CORS answer;
    //    the original's middleware (matcher has no method filter) denies keyless.
    isRemoteDenied(
      await post("/v1/chat/completions", {
        method: "OPTIONS",
        headers: { "x-forwarded-for": "203.0.113.9" },
        body: "",
      }),
      "optionsRemote",
    );

    // 8. Keyless local control, still under requireApiKey=false: admitted (loopback
    //    socket, no proxy marker, no Origin), so RUST serves it and the mock is called —
    //    nothing in this settings state would 401 a keyless request anywhere. A remote
    //    body or an untouched mock here means the guard misclassified in the other
    //    direction. Streaming body: the wired live path.
    const keyless = await post("/v1/chat/completions", {
      body: JSON.stringify({
        model: "guardmock/guard-model",
        stream: true,
        max_tokens: 32,
        messages: [{ role: "user", content: "guard rehearsal: keyless local control." }],
      }),
    });
    const keylessFrames = (keyless.text.match(/chat\.completion\.chunk/g) || []).length;
    check(
      "keylessLocalReachesRustMock",
      keyless.status === 200
        && (keyless.text.includes("text/event-stream") || keylessFrames >= 3)
        && keyless.text.includes("data: [DONE]")
        && !keyless.text.includes(remoteBody.error),
      `status=${keyless.status} frames=${keylessFrames} tail=${keyless.text.slice(-80).replace(/\n/g, " ")}`,
    );

    // 9. Legitimate local request with the gateway key still streams from Rust with
    //    exactly one upstream call — the local contract is unchanged.
    const legit = await post("/v1/chat/completions", {
      headers: { authorization: `Bearer ${gatewayKey}` },
      body: JSON.stringify({
        model: "guardmock/guard-model",
        stream: true,
        max_tokens: 32,
        messages: [{ role: "user", content: "guard rehearsal: say hi." }],
      }),
    });
    const legitText = legit.text;
    const frames = (legitText.match(/chat\.completion\.chunk/g) || []).length;
    const legitOk = legit.status === 200
      && (legitText.includes("text/event-stream") || frames >= 3)
      && legitText.includes("data: [DONE]");
    check(
      "localLegitStreamsFromRust",
      legitOk,
      `status=${legit.status} frames=${frames} tail=${legitText.slice(-80).replace(/\n/g, " ")}`,
    );
    const rustLines = doorLog.split("\n").filter(line => line.includes("RUST-CHAT"));
    // The live path logs the RESOLVED provider (openai-compatible-chat-<id>), not the
    // client alias; match the resolved model instead. Both local admissions (keyless
    // control and keyed request) must have been answered by Rust — one line each.
    const answeredByRust = rustLines.filter(line =>
      line.includes("answered by Rust:") && line.includes("/guard-model"),
    ).length;
    check(
      "rustLogLines",
      answeredByRust === 2,
      `rustAnswers=${answeredByRust} rust-chat lines: ${rustLines.slice(-5).join(" | ").slice(0, 400) || "(none)"}`,
    );

    // The bypass closure, counted: every remote/hostile/forged scenario above left the
    // mock untouched; exactly the two LOCAL admissions (keyless control + legit) called
    // it. One extra call is a guard misfire the 401 asserts alone would not catch.
    check("mockUpstreamCalls", mockCalls === 2, `mockCalls=${mockCalls}`);
  } catch (error) {
    console.error(`guard-rehearsal: infra failure: ${error.message}`);
    console.error(doorLog.slice(-1200));
    mockServer.close();
    launcherChild?.kill("SIGTERM");
    process.exit(2);
  }

  mockServer.close();
  launcherChild?.kill("SIGTERM");
  await new Promise(resolve => launcherChild?.once("exit", resolve));

  // Orphan hygiene (HANDOFF rule: after every front-door run check for leftovers).
  const orphans = spawnSync("pgrep", ["-fl", "record-launcher|rouster9|next-server|front-door-launcher"], { encoding: "utf8" });
  const leftovers = (orphans.stdout || "").trim();
  if (leftovers) console.log(`ORPHANS: ${leftovers.split("\n").join(" | ")}`);

  const failed = errors.length;
  console.log(`SUMMARY ${failed === 0 ? "PASS" : "FAIL"} checks=${Object.keys(checks).length} failures=${failed} mockCalls=${mockCalls}`);
  console.log(JSON.stringify({ checks, mockCalls }, null, 2));
  process.exit(failed === 0 ? 0 : 1);
}

main();
