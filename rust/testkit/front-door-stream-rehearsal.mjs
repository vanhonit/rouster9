// Rehearsal contract: POST /v1/chat/completions with stream:true must be
// ANSWERED BY THE RUST FRONT DOOR with a real SSE stream, the upstream usage
// frame must reach the client, and the sandbox DB must hold the usage row —
// and the SAME seeded node must then answer a TRANSLATED streaming request
// (F7b d): an Anthropic-format client (POST /v1/messages, claude source
// format) whose openai-compatible loopback upstream makes the Rust front door
// run the F5 transform in translate mode (openai upstream SSE -> Anthropic
// SSE), not passthrough.
//
// GREEN — passthrough contract (all six must hold):
//   1. HTTP status 200
//   2. content-type: text/event-stream
//   3. the raw response body carries SSE frames ("data: ..." lines)
//   4. the front door logged "[RUST-CHAT] answered by Rust: <provider>/<model>"
//   5. a client SSE frame carries the mock upstream's usage numbers verbatim
//      (stream_options include_usage shape: usage {prompt_tokens, completion_tokens, total_tokens})
//   6. the sandbox DB (<DATA_DIR>/db/data.sqlite — Database::start_in via
//      rust/nr-paths/src/db_paths.rs) holds the passthrough usageHistory row (id ASC
//      first) with nonzero promptTokens (usage_repo.rs INSERT, camelCase columns)
//
// GREEN — translated contract (all six must hold):
//   7. the /v1/messages request logged "[RUST-CHAT] answered by Rust" and NO
//      "[RUST-CHAT] deferred to Node" line for it (the gate admits the loopback
//      node, ADR-051; the handler owns POST /v1/messages, units/mod.rs route_9).
//      A deferral is a port gap in rust/app — summary.translated.portGap carries
//      the exact stderr reason; do not loosen this check to call that green.
//   8. HTTP status 200 and content-type: text/event-stream
//   9. the body carries the Anthropic event frames in order: message_start,
//      content_block_start, content_block_delta x4, content_block_stop,
//      message_delta, message_stop (open-sse/translator/response/openai-to-claude.js;
//      frame shape per the F5 oracle scenario translate-claude-upstream-openai-client)
//  10. every content_block_delta is a text_delta carrying the mock's content
//      deltas (rust-stream-1 .. rust-stream-4) in upstream order
//  11. the sequence ends with a message_stop terminal
//  12. the sandbox DB holds the second usageHistory row for that request with
//      nonzero promptTokens — usageHistoryRows incremented by the translated request
//
// The gate (rust/app/src/units/nr_chat_gate.rs) admits streaming only when every selected
// connection's providerSpecificData.baseUrl host is a loopback literal; this rehearsal points
// the openai-compatible node at 127.0.0.1, so the gate admits it. A JSON non-streaming answer
// (Node fallback shape) is red: checks 2-3 fail. Check 5 needs the streamed usage frame, and
// check 6 needs the live SSE pump to call saveRequestUsage on stream completion (the pump
// slice, in flight at the time of writing): until it lands, red exit 1 is the expected result.
//
// SANDBOX ONLY: the front door is started through front-door-launcher.mjs (fresh HOME
// and DATA_DIR under rust/testkit/.scratch/front-door, the test secrets, the launcher's
// mock seam), exactly like the 2026-12-17 DeepSeek live smoke. This script talks to
// 127.0.0.1 only, never reads or writes the real ~/.9router, makes no git writes and
// imports nothing outside the Node standard library. It also starts its own mock SSE
// upstream (in-process, loopback 20246) that answers with OpenAI chat chunks, the
// stream_options include_usage usage frame, and data: [DONE], and points the
// openai-compatible node's baseUrl at it; the upstream credential below is a fake
// accepted by that mock. After the run it re-opens the sandbox DB read-only
// (node:sqlite) to report and check the persisted usage row.
//
// Run: node rust/testkit/front-door-stream-rehearsal.mjs
//      (Node v24.19.0, from the repo root; exit 0 green, 1 red contract, 2 infra)
import { spawn, spawnSync } from "node:child_process";
import http from "node:http";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import process from "node:process";

const root = "/Users/honnguyen/Workspace/9router";
const launcher = `${root}/rust/testkit/front-door-launcher.mjs`;
const scratch = `${root}/rust/testkit/.scratch`;
// Fixed loopback ports: 20233 is the front door under test, 20246 this script's mock.
// 20127/20128 are never touched (SSH forward + dev port), 20231/20232/20240 belong to
// the other testkit launchers.
const port = "20233";
const mockPort = 20246;
const base = `http://127.0.0.1:${port}`;
// The launcher's test-only INITIAL_PASSWORD (never a real credential).
const password = "TEST-PASSWORD-ONLY";
const prefix = "rstream";
const model = "stream-model";
const clientModel = `${prefix}/${model}`;
const providerKey = "sk-rehearsal-fake-key-not-a-secret";
// The mock upstream's usage frame (stream_options include_usage shape): a final chunk
// with empty choices and these token counts. Checks 5-6 assert these numbers reach the
// client verbatim and land in the sandbox DB's usageHistory row — estimation must not
// replace them.
const upstreamUsage = { prompt_tokens: 7, completion_tokens: 5, total_tokens: 12 };
// The mock's content deltas (index 1..4, one `data:` chunk each, before the finish chunk).
const mockDeltas = [1, 2, 3, 4].map(index => `rust-stream-${index} `);
// The translated Anthropic frame sequence (openai-to-claude.js): message_start on the first
// chunk, content_block_start on the first text, one text_delta per content chunk,
// content_block_stop + message_delta on the finish chunk, then the message_stop terminal.
const expectedTranslatedTypes = [
  "message_start",
  "content_block_start",
  "content_block_delta",
  "content_block_delta",
  "content_block_delta",
  "content_block_delta",
  "content_block_stop",
  "message_delta",
  "message_stop",
];

const summary = {
  script: "rust/testkit/front-door-stream-rehearsal.mjs",
  contract:
    "stream:true chat on /v1/chat/completions is answered by Rust: 200 + text/event-stream + SSE frames + [RUST-CHAT] answered by Rust + the mock's usage frame forwarded verbatim + the passthrough sandbox-DB usageHistory row with nonzero promptTokens; then a TRANSLATED streaming request (POST /v1/messages, Anthropic client, claude format) on the same seeded node is answered by Rust through the F5 translate transform: 200 + text/event-stream + message_start/content_block_start/content_block_delta x4/content_block_stop/message_delta/message_stop in order, the mock's deltas inside text_delta fields, a message_stop terminal, and the second usageHistory row with nonzero promptTokens",
  pass: false,
  failure: null, // "contract" (red contract, incl. usage checks) | "infra" (sandbox could not run)
  checks: {
    status200: false,
    contentTypeEventStream: false,
    sseFrames: false,
    rustAnswered: false,
    sseUsageFrame: false,
    usageRow: false,
    translatedRustAnswered: false,
    translatedStatus200: false,
    translatedContentTypeEventStream: false,
    translatedFrameSequence: false,
    translatedContentDeltas: false,
    translatedUsageRow: false,
  },
  request: { url: `${base}/v1/chat/completions`, model: clientModel, stream: true },
  http: { status: null, contentType: null, bytes: 0, sha256: null },
  sse: {
    frames: 0,
    hasDone: false,
    nonStreamingJson: false,
    usageFrame: { present: false, emptyChoices: false, promptTokens: null, completionTokens: null, totalTokens: null },
    preview: "",
  },
  rustChat: { answered: false, answeredLine: null, deferredReasons: [], lines: [] },
  sandbox: { port, mockPort, launcher, data: null, home: null },
  mock: { requestsSeen: 0, firstPath: null },
  // Post-run read-only look at the sandbox DB (<data>/db/data.sqlite). Report-only for
  // requestDetails; usageHistory backs checks.usageRow. The same file serves the Node
  // fallback, so a row alone does not prove the writer — that is checks.rustAnswered's job.
  usage: {
    dbFile: null,
    dbLoggedFile: null,
    dbDriver: null,
    opened: false,
    usageHistoryRows: null,
    usageRows: [],
    modelRows: 0,
    promptTokens: null,
    completionTokens: null,
    translatedPromptTokens: null,
    translatedCompletionTokens: null,
    requestDetailsRows: null,
  },
  // The translated streaming request: an Anthropic-format client on the same seeded node.
  translated: {
    request: { url: `${base}/v1/messages`, model: clientModel, stream: true, maxTokens: 32 },
    http: { status: null, contentType: null, bytes: 0, sha256: null },
    sse: {
      eventCount: 0,
      events: [],
      framesVerbatim: [],
      seenDeltas: [],
      deltaKindsTextOnly: null,
      preview: "",
    },
    rustChat: { answered: false, deferred: false, lines: [], deferredLines: [] },
    expectedTypes: expectedTranslatedTypes,
    expectedDeltas: mockDeltas,
    portGap: null, // exact "[RUST-CHAT] deferred to Node: <reason>" reason when the door defers
  },
  orphansAfter: [],
  errors: [],
};
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const countLines = (haystack, needle) => haystack.split(needle).length - 1;

function finish() {
  console.log(JSON.stringify(summary, null, 2));
  process.exit(summary.failure === "infra" ? 2 : summary.pass ? 0 : 1);
}
function infra(message) {
  summary.failure = "infra";
  summary.errors.push(message);
  finish();
}

// The rehearsal refuses to share a port with a stale front door: it must start its own
// sandboxed instance through the launcher, never inherit one it did not launch.
async function assertPortFree(hostname, portNumber, label) {
  const free = await new Promise(resolve => {
    const probe = http.get({ hostname, port: portNumber, path: "/", timeout: 1000 }, response => {
      response.resume();
      resolve(false);
    });
    probe.on("error", () => resolve(true));
    probe.on("timeout", () => {
      probe.destroy();
      resolve(false);
    });
  });
  if (!free) infra(`127.0.0.1:${portNumber} (${label}) is already in use; stop that listener by its literal pid first — this script only runs its own sandbox`);
}

// The in-process mock SSE upstream the openai-compatible node points at.
function startMock() {
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      if (req.method === "GET" && req.url === "/health") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ ok: true }));
        return;
      }
      if (req.method === "POST") {
        let raw = "";
        req.setEncoding("utf8");
        req.on("data", chunk => {
          raw += chunk;
        });
        req.on("end", () => {
          summary.mock.requestsSeen += 1;
          if (summary.mock.firstPath === null) {
            summary.mock.firstPath = req.url;
          }
          res.writeHead(200, {
            "content-type": "text/event-stream",
            "cache-control": "no-cache",
            connection: "keep-alive",
          });
          let index = 0;
          const timer = setInterval(() => {
            index += 1;
            if (index >= 5) {
              res.write(`data: ${JSON.stringify({
                id: "chatcmpl_rehearsal",
                object: "chat.completion.chunk",
                choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
              })}\n\n`);
              // The include_usage frame: empty choices + usage, after the finish chunk,
              // before [DONE] — the same shape a real OpenAI-compatible upstream sends.
              res.write(`data: ${JSON.stringify({
                id: "chatcmpl_rehearsal",
                object: "chat.completion.chunk",
                choices: [],
                usage: upstreamUsage,
              })}\n\n`);
              res.write("data: [DONE]\n\n");
              clearInterval(timer);
              res.end();
              return;
            }
            res.write(`data: ${JSON.stringify({
              id: "chatcmpl_rehearsal",
              object: "chat.completion.chunk",
              choices: [{ index: 0, delta: { content: `rust-stream-${index} ` }, finish_reason: null }],
            })}\n\n`);
          }, 5);
          res.on("close", () => clearInterval(timer));
        });
        return;
      }
      res.writeHead(404, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: "not found" }));
    });
    server.once("error", error => reject(error));
    server.listen(mockPort, "127.0.0.1", () => resolve(server));
  });
}

let launcherChild = null;
let doorOutput = "";
function collectDoorOutput(chunk) {
  doorOutput += chunk;
  if (doorOutput.length > 400 * 1024) doorOutput = doorOutput.slice(-400 * 1024);
}
function stopLauncher() {
  if (!launcherChild || launcherChild.exitCode !== null || launcherChild.signalCode) return Promise.resolve();
  return new Promise(resolve => {
    const killed = setTimeout(() => {
      launcherChild.kill("SIGKILL");
      resolve();
    }, 5000);
    launcherChild.once("exit", () => {
      clearTimeout(killed);
      resolve();
    });
    launcherChild.kill("SIGTERM");
  });
}
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => {
    stopLauncher().then(() => process.exit(130));
  });
}

async function waitHealthy(timeoutMs = 90000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (launcherChild.exitCode !== null) {
      infra(`front-door-launcher exited early with code ${launcherChild.exitCode}: ${doorOutput.slice(-800)}`);
    }
    try {
      const response = await fetch(`${base}/api/health`, { signal: AbortSignal.timeout(2000) });
      if (response.ok) return;
    } catch {}
    await sleep(250);
  }
  infra(`front door on ${base} never became healthy: ${doorOutput.slice(-800)}`);
}

// Management-API calls run while the Node original behind the front door may still be
// booting: retry network errors and 5xx, never a real 4xx.
async function api(path, options = {}, retries = 30) {
  for (let attempt = 0; ; attempt += 1) {
    let response;
    try {
      response = await fetch(base + path, {
        ...options,
        headers: { "content-type": "application/json", ...(options.headers || {}) },
        signal: AbortSignal.timeout(15000),
      });
    } catch (error) {
      if (attempt >= retries) throw error;
      await sleep(1000);
      continue;
    }
    if (response.status >= 500 && attempt < retries) {
      const text = await response.text();
      await sleep(1000);
      continue;
    }
    const text = await response.text();
    if (!response.ok) throw new Error(`${path} ${response.status}: ${text.slice(0, 300)}`);
    return { headers: response.headers, body: text ? JSON.parse(text) : {} };
  }
}

// Post-run, read-only look at the sandbox DB (runs after the launcher was stopped, so its
// graceful close has checkpointed; a read-only connection walks the WAL too). The file is
// where Database::start_in opens it: <DATA_DIR>/db/data.sqlite (DbPaths::new in
// rust/nr-paths/src/db_paths.rs). usageHistory backs checks.usageRow + checks.translatedUsageRow
// (camelCase columns, usage_repo.rs INSERT); requestDetails is report-only. The same file
// serves the Node fallback, so a row alone does not prove which side wrote it — that is
// checks.rustAnswered's job; these checks prove the usage pipeline persisted one row per
// request with real prompt tokens. A sandbox DB that cannot be opened is infra, not contract red.
async function readSandboxUsage() {
  if (!summary.sandbox.data) return;
  const dbFile = `${summary.sandbox.data}/db/data.sqlite`;
  summary.usage.dbFile = dbFile;
  const logged = doorOutput.match(/\[DB\] front door opened (.+?) \(driver ([^)]+)\)/);
  if (logged) {
    summary.usage.dbLoggedFile = logged[1];
    summary.usage.dbDriver = logged[2];
  }
  let db;
  try {
    const { DatabaseSync } = await import("node:sqlite");
    db = new DatabaseSync(dbFile, { readOnly: true });
  } catch (error) {
    infra(`sandbox DB ${dbFile} could not be opened read-only: ${error.message}`);
    return;
  }
  try {
    // Row order identifies the two requests: the passthrough stream completes and its
    // writes flush (5.5 s sleep) BEFORE the translated /v1/messages request starts, so
    // id ASC (AUTOINCREMENT) puts the passthrough row first, the translated row second.
    const rows = db
      .prepare("SELECT provider, model, promptTokens, completionTokens, status FROM usageHistory ORDER BY id ASC")
      .all();
    summary.usage.usageHistoryRows = rows.length;
    summary.usage.usageRows = rows.slice(0, 5).map(row => ({
      provider: row.provider,
      model: row.model,
      promptTokens: row.promptTokens,
      completionTokens: row.completionTokens,
      status: row.status,
    }));
    summary.usage.modelRows = rows.filter(
      row => row.model === model || row.model === clientModel,
    ).length;
    const passthroughRow = rows[0] ?? null;
    const translatedRow = rows[1] ?? null;
    summary.usage.passthroughRowModel = passthroughRow?.model ?? null;
    summary.usage.translatedRowModel = translatedRow?.model ?? null;
    if (passthroughRow) {
      summary.usage.promptTokens = Number(passthroughRow.promptTokens);
      summary.usage.completionTokens = Number(passthroughRow.completionTokens);
    }
    if (translatedRow) {
      summary.usage.translatedPromptTokens = Number(translatedRow.promptTokens);
      summary.usage.translatedCompletionTokens = Number(translatedRow.completionTokens);
    }
    // streamingHandler.js:140-152: the completion row under the stream id carries the streamed
    // content (safeContent), type "streaming", status "success"; the start row's
    // "[Streaming in progress...]" placeholder (streamingHandler.js:113) must be gone.
    // requestDetails.id is a UUID (not monotonic), so timestamp orders the two requests.
    const detailRows = db
      .prepare(
        "SELECT data FROM requestDetails WHERE json_extract(data, '$.model') = ? OR json_extract(data, '$.model') = ? ORDER BY timestamp ASC",
      )
      .all(model, clientModel);
    summary.usage.requestDetailsRows = detailRows.length;
    const detail = detailRows[0] ? JSON.parse(detailRows[0].data) : null;
    summary.usage.requestDetail = detail
      ? {
          type: detail.response?.type ?? null,
          status: detail.status ?? null,
          contentIsPlaceholder: detail.response?.content === "[Streaming in progress...]",
          contentPreview: typeof detail.response?.content === "string" ? detail.response.content.slice(0, 40) : null,
        }
      : null;
    const translatedDetail = detailRows[1] ? JSON.parse(detailRows[1].data) : null;
    summary.usage.translatedRequestDetail = translatedDetail
      ? {
          type: translatedDetail.response?.type ?? null,
          status: translatedDetail.status ?? null,
          contentPreview: typeof translatedDetail.response?.content === "string" ? translatedDetail.response.content.slice(0, 40) : null,
        }
      : null;
    summary.usage.opened = true;
  } catch (error) {
    infra(`sandbox DB ${dbFile} could not be read: ${error.message}`);
    return;
  } finally {
    db.close();
  }
  // Passthrough usage row: the first row (id ASC), seeded model, nonzero prompt tokens.
  // The row TOTAL is gated in translatedUsageRow (=== 2): when the translated request is
  // deferred to Node, the Node answer writes its own row and the total moves anyway —
  // this check must stay green on the passthrough contract alone.
  summary.checks.usageRow =
    summary.usage.usageHistoryRows >= 1 &&
    (summary.usage.passthroughRowModel === model || summary.usage.passthroughRowModel === clientModel) &&
    (summary.usage.promptTokens ?? 0) > 0;
  // Translated usage row: exactly one more usageHistory row for the /v1/messages request
  // (usageHistoryRows incremented by it) with nonzero promptTokens.
  summary.checks.translatedUsageRow =
    summary.usage.usageHistoryRows === 2 &&
    (summary.usage.translatedRowModel === model || summary.usage.translatedRowModel === clientModel) &&
    (summary.usage.translatedPromptTokens ?? 0) > 0;
  const d = summary.usage.requestDetail;
  summary.checks.requestDetailRow =
    summary.usage.requestDetailsRows >= 1 &&
    !!d &&
    d.type === "streaming" &&
    d.status === "success" &&
    d.contentIsPlaceholder === false &&
    !!d.contentPreview &&
    d.contentPreview.length > 0;
  summary.pass = Object.values(summary.checks).every(Boolean);
  if (!summary.pass && summary.failure === null) summary.failure = "contract";
  // The HTTP phase marks failure "contract" while usageRow is still undecided; a run that
  // turned fully green after the DB read must exit 0.
  if (summary.pass && summary.failure === "contract") summary.failure = null;
}

async function main() {
  await assertPortFree("127.0.0.1", Number(port), "front door 20233");
  await assertPortFree("127.0.0.1", mockPort, "mock upstream 20246");

  const mockServer = await startMock();
  try {
    // The ONLY sanctioned way to start the front door under test: the isolated launcher
    // (fresh HOME/DATA_DIR under the testkit scratch, test secrets, NR_RUST_CHAT=1).
    launcherChild = spawn(process.execPath, [launcher], {
      env: { ...process.env, PORT: port, NR_RUST_CHAT: "1" },
      stdio: ["ignore", "pipe", "pipe"],
    });
    launcherChild.stdout.on("data", collectDoorOutput);
    launcherChild.stderr.on("data", collectDoorOutput);
    launcherChild.once("exit", (code, signal) => {
      if (summary.sandbox.data === null && summary.failure === null) {
        summary.failure = "infra";
        summary.errors.push(`front-door-launcher exited before the rehearsal ran (code ${code} signal ${signal})`);
      }
    });

    await waitHealthy();

    // Prove the sandbox: the launcher writes where it put the fresh HOME/DATA_DIR.
    let current = {};
    try {
      current = JSON.parse(await readFile(`${scratch}/front-door/current.json`, "utf8"));
    } catch (error) {
      infra(`cannot read the launcher sandbox descriptor: ${error.message}`);
    }
    if (current.port !== port || !current.data?.startsWith(`${scratch}/`) || !current.home?.startsWith(`${scratch}/`)) {
      infra(`launcher sandbox descriptor is not the isolated testkit scratch: ${JSON.stringify(current)}`);
    }
    summary.sandbox.data = current.data;
    summary.sandbox.home = current.home;

    // Seed the sandbox through the management API (same recipe as seed.mjs). Verified
    // equivalent to the live tests' `live_database` (nr_chat_handler.rs): POST
    // /api/provider-nodes creates the openai-compatible node (prefix rstream, apiType
    // "chat", baseUrl the mock), then POST /api/providers builds the connection with
    // authType "apikey", isActive true and providerSpecificData {prefix, apiType,
    // baseUrl: node.baseUrl, nodeName} copied from that node (src/app/api/providers/route.js),
    // the same providerSpecificData.baseUrl/authType/apiType shape the live tests seed
    // directly via createProviderConnection + createProviderNode. requireApiKey defaults to
    // true (settingsRepo.js / settings_repo.rs), so the gateway key created below is what
    // the contract request must present — the live tests instead set requireApiKey false
    // because they call the handler in-process without HTTP auth.
    const login = await api("/api/auth/login", { method: "POST", body: JSON.stringify({ password }) });
    const auth = { cookie: login.headers.get("set-cookie")?.split(";")[0] || "" };

    // streamingHandler.js:107-117,140-152 write two requestDetails rows per stream under one
    // id, but saveRequestDetail drops them while `enableObservability` is off, and that is the
    // repository default (settingsRepo.js:42). The dashboard switch is what makes the rows
    // observable, so the rehearsal turns it on through the same settings API the dashboard uses.
    // `api()` throws on any non-2xx status (line 264), so reaching here means the switch is on.
    await api("/api/settings", {
      method: "PATCH",
      headers: auth,
      body: JSON.stringify({ enableObservability: true }),
    });

    const node = await api("/api/provider-nodes", {
      method: "POST",
      headers: auth,
      body: JSON.stringify({
        name: "TEST Rust Stream Rehearsal",
        prefix,
        apiType: "chat",
        baseUrl: `http://127.0.0.1:${mockPort}/v1`,
        type: "openai-compatible",
      }),
    });
    const provider = node.body?.node?.id;
    if (typeof provider !== "string" || !provider.startsWith("openai-compatible-")) {
      infra(`provider node id is not openai-compatible: ${JSON.stringify(node.body).slice(0, 300)}`);
    }
    await api("/api/providers", {
      method: "POST",
      headers: auth,
      body: JSON.stringify({
        provider,
        name: "TEST Rust Stream Key",
        apiKey: providerKey,
        defaultModel: model,
      }),
    });
    await api("/api/models/custom", {
      method: "POST",
      headers: auth,
      body: JSON.stringify({ providerAlias: prefix, id: model, name: "TEST Rust Stream Model" }),
    });
    const gateway = await api("/api/keys", {
      method: "POST",
      headers: auth,
      body: JSON.stringify({ name: "TEST Rust Stream Rehearsal Key" }),
    });
    const gatewayKey = gateway.body?.key;
    if (typeof gatewayKey !== "string" || gatewayKey.length < 8) {
      infra(`gateway key seeding failed: ${JSON.stringify(gateway.body).slice(0, 300)}`);
    }

    // THE CONTRACT REQUEST: streaming chat through the front door.
    const response = await fetch(`${base}/v1/chat/completions`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: `Bearer ${gatewayKey}`,
      },
      body: JSON.stringify({
        model: clientModel,
        stream: true,
        max_tokens: 32,
        messages: [{ role: "user", content: "Rust streaming rehearsal: say hi." }],
      }),
      signal: AbortSignal.timeout(60000),
    });
    const raw = Buffer.from(await response.arrayBuffer());
    const text = raw.toString("utf8");

    summary.http.status = response.status;
    summary.http.contentType = response.headers.get("content-type");
    summary.http.bytes = raw.length;
    summary.http.sha256 = createHash("sha256").update(raw).digest("hex");
    const contentType = String(summary.http.contentType || "");
    summary.sse.frames = (text.match(/^data: /gm) || []).length;
    summary.sse.hasDone = text.includes("data: [DONE]");
    summary.sse.nonStreamingJson = contentType.includes("application/json");
    summary.sse.preview = text.slice(0, 1200);
    // The mock's usage frame must reach the client: a parsed data frame whose usage carries
    // the upstream numbers verbatim. The include_usage chunk has empty choices — reported as
    // sse.usageFrame.emptyChoices, but the contract is the forwarded values (checks below),
    // so a translation-path frame with usage riding another chunk still counts.
    for (const line of text.split("\n")) {
      if (!line.startsWith("data: ")) continue;
      const payload = line.slice("data: ".length);
      if (payload === "[DONE]") continue;
      let chunk;
      try {
        chunk = JSON.parse(payload);
      } catch {
        continue;
      }
      const usage = chunk?.usage;
      const promptTokens = Number(usage?.prompt_tokens);
      const completionTokens = Number(usage?.completion_tokens);
      const totalTokens = Number(usage?.total_tokens);
      if (!Number.isFinite(promptTokens) || !Number.isFinite(completionTokens) || !Number.isFinite(totalTokens)) {
        continue;
      }
      summary.sse.usageFrame = {
        present: true,
        emptyChoices: Array.isArray(chunk.choices) && chunk.choices.length === 0,
        promptTokens,
        completionTokens,
        totalTokens,
      };
    }

    summary.rustChat.lines = doorOutput
      .split("\n")
      .filter(line => line.includes("[RUST-CHAT]"))
      .map(line => line.trim())
      .slice(-40);
    summary.rustChat.deferredReasons = [
      ...doorOutput.matchAll(/\[RUST-CHAT\] deferred to Node: (.+)/g),
    ].map(match => match[1]);
    const answered = doorOutput.match(/\[RUST-CHAT\] answered by Rust: (.+)/);
    if (answered) {
      summary.rustChat.answered = true;
      summary.rustChat.answeredLine = answered[0].trim();
    }

    summary.checks.status200 = response.status === 200;
    summary.checks.contentTypeEventStream = contentType.includes("text/event-stream");
    summary.checks.sseFrames = summary.sse.frames >= 1;
    summary.checks.rustAnswered = summary.rustChat.answered;
    summary.checks.sseUsageFrame =
      summary.sse.usageFrame.present
      && summary.sse.usageFrame.promptTokens === upstreamUsage.prompt_tokens
      && summary.sse.usageFrame.completionTokens === upstreamUsage.completion_tokens
      && summary.sse.usageFrame.totalTokens === upstreamUsage.total_tokens;
    // streamingHandler flush: the passthrough request's writes drain (5 s batching timer)
    // BEFORE the second request starts, so usageHistory row order identifies the requests.
    await sleep(5500);

    // ---- THE TRANSLATED REQUEST: an Anthropic-format client on the same seeded node ----
    // POST /v1/messages (claude source format) against the openai-compatible loopback node:
    // the Rust handler owns this streaming-class route (units/mod.rs route_9), the gate must
    // admit it (loopback baseUrl, ADR-051), and the live pump must run the F5 transform in
    // translate mode (openai upstream SSE -> Anthropic SSE, openai-to-claude.js). A
    // "[RUST-CHAT] deferred to Node" line here is a rust/app port gap, not a nuance: the
    // exact reason lands in summary.translated.portGap and the checks stay red.
    const answeredBefore = countLines(doorOutput, "[RUST-CHAT] answered by Rust");
    const deferredBefore = countLines(doorOutput, "[RUST-CHAT] deferred to Node");
    const outputBefore = doorOutput.length;
    try {
      const translated = await fetch(`${base}/v1/messages`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          authorization: `Bearer ${gatewayKey}`,
        },
        body: JSON.stringify({
          model: clientModel,
          max_tokens: 32,
          stream: true,
          messages: [{ role: "user", content: "Rust translated rehearsal: say hi." }],
        }),
        signal: AbortSignal.timeout(60000),
      });
      const translatedRaw = Buffer.from(await translated.arrayBuffer());
      const translatedText = translatedRaw.toString("utf8");
      await sleep(300); // let the door's trailing stderr lines land before attribution

      summary.translated.http.status = translated.status;
      summary.translated.http.contentType = translated.headers.get("content-type");
      summary.translated.http.bytes = translatedRaw.length;
      summary.translated.http.sha256 = createHash("sha256").update(translatedRaw).digest("hex");

      // The Anthropic frames are `event: <type>` + `data: <json>` pairs (formatSSE, claude
      // format): collect them in order; a data-only frame falls back to its JSON `type`.
      const events = [];
      for (const frame of translatedText.split("\n\n")) {
        if (!frame.trim()) continue;
        let type = null;
        let payload = null;
        for (const line of frame.split("\n")) {
          if (line.startsWith("event: ")) type = line.slice("event: ".length).trim();
          else if (line.startsWith("data: ")) {
            const data = line.slice("data: ".length);
            try {
              payload = JSON.parse(data);
            } catch {
              payload = null;
            }
          }
        }
        const resolved = type || (payload && typeof payload.type === "string" ? payload.type : null);
        events.push({ type: resolved, data: payload, raw: frame });
      }
      const types = events.map(event => event.type);
      summary.translated.sse.eventCount = events.length;
      summary.translated.sse.events = types;
      summary.translated.sse.framesVerbatim = events.slice(0, 12).map(event => event.raw);
      summary.translated.sse.preview = translatedText.slice(0, 1200);
      let deltaKindsTextOnly = true;
      for (const event of events) {
        if (event.type !== "content_block_delta") continue;
        if (event.data?.delta?.type === "text_delta") {
          summary.translated.sse.seenDeltas.push(event.data.delta.text);
        } else {
          deltaKindsTextOnly = false;
        }
      }
      summary.translated.sse.deltaKindsTextOnly = deltaKindsTextOnly;

      // Rust-chat attribution: the lines the door printed during THIS request only.
      summary.translated.rustChat.lines = doorOutput
        .slice(outputBefore)
        .split("\n")
        .filter(line => line.includes("[RUST-CHAT]"))
        .map(line => line.trim());
      summary.translated.rustChat.answered =
        countLines(doorOutput, "[RUST-CHAT] answered by Rust") > answeredBefore;
      summary.translated.rustChat.deferred =
        countLines(doorOutput, "[RUST-CHAT] deferred to Node") > deferredBefore;
      summary.translated.rustChat.deferredLines = [
        ...doorOutput.slice(outputBefore).matchAll(/\[RUST-CHAT\] deferred to Node: (.+)/g),
      ].map(match => match[1]);
      const translatedAnswered = doorOutput
        .slice(outputBefore)
        .match(/\[RUST-CHAT\] answered by Rust: (.+)/);
      if (translatedAnswered) {
        summary.translated.rustChat.answeredLine = translatedAnswered[0].trim();
      }
      if (!summary.translated.rustChat.answered && summary.translated.rustChat.deferredLines.length > 0) {
        summary.translated.portGap = summary.translated.rustChat.deferredLines[0];
      }

      summary.checks.translatedRustAnswered =
        summary.translated.rustChat.answered && !summary.translated.rustChat.deferred;
      summary.checks.translatedStatus200 = translated.status === 200;
      summary.checks.translatedContentTypeEventStream = String(
        summary.translated.http.contentType || "",
      ).includes("text/event-stream");
      summary.checks.translatedFrameSequence =
        JSON.stringify(types) === JSON.stringify(expectedTranslatedTypes) &&
        types[types.length - 1] === "message_stop";
      summary.checks.translatedContentDeltas =
        deltaKindsTextOnly &&
        JSON.stringify(summary.translated.sse.seenDeltas) === JSON.stringify(mockDeltas);
      // checks.translatedUsageRow is decided after the launcher stopped, in readSandboxUsage().
    } catch (error) {
      summary.failure = "contract";
      summary.errors.push(`translated request: ${error?.name}: ${error?.message}`);
    }

    // Flush the translated request's writes too, before the launcher stops.
    await sleep(5500);
    // checks.usageRow + checks.translatedUsageRow are decided after the launcher stopped,
    // in readSandboxUsage().
    summary.pass = Object.values(summary.checks).every(Boolean);
    if (!summary.pass) summary.failure = "contract";
  } catch (error) {
    summary.failure = summary.failure ?? "infra";
    summary.errors.push(`${error?.name}: ${error?.message}`);
  } finally {
    await stopLauncher();
    mockServer.close();
  }

  // Orphan hygiene report (HANDOFF rule: after every front-door run check for leftovers).
  const orphans = spawnSync("pgrep", ["-fl", "record-launcher|rouster9|next-server|mock-upstream|front-door-launcher"], {
    encoding: "utf8",
  });
  summary.orphansAfter = (orphans.stdout || "")
    .split("\n")
    .filter(line => line.trim() && String(line.split(" ")[0]) !== String(process.pid))
    .map(line => line.trim())
    .slice(0, 10);

  // Last: the read-only sandbox DB check. The launcher is stopped and the mock closed, so
  // the DB's graceful close has run; this may still flip failure to infra (exit 2) when the
  // sandbox DB is not where Database::start_in puts it.
  await readSandboxUsage();

  finish();
}

await main();
