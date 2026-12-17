// F4b differential harness (ADR-046): the chat handler's pre-core services, ORIGINAL vs the Rust
// port `rust/nr-chat-seams`, over SQLite states seeded through the ORIGINAL repositories. The
// Rust probe (`examples/f4b_seams_probe.rs`) opens a byte copy of the same database.
//
// Usage (from rust/testkit): node --import ./d1-loader-register.mjs f4b-seams-diff.mjs [--selftest]
// Every seeded key is an obvious fake (`test-key-only-*`); the harness never reads real data.
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error("Usage (from rust/testkit): node --import ./d1-loader-register.mjs f4b-seams-diff.mjs [--selftest]");
  process.exit(2);
}

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const realHome = process.env.HOME;
const scratch = mkdtempSync(path.join(scratchRoot, "f4b-seams-"));
const selftest = process.argv.includes("--selftest");

// Isolated environment BEFORE any app module loads.
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
const offline = () => Promise.reject(new Error("offline"));
globalThis.fetch = offline;

const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const driver = await load("src/lib/db/driver.js");
await driver.getAdapter();
const [settingsRepo, keysRepo, combosRepo, nodesRepo, connectionsRepo, aliasRepo] = await Promise.all([
  load("src/lib/db/repos/settingsRepo.js"),
  load("src/lib/db/repos/apiKeysRepo.js"),
  load("src/lib/db/repos/combosRepo.js"),
  load("src/lib/db/repos/nodesRepo.js"),
  load("src/lib/db/repos/connectionsRepo.js"),
  load("src/lib/db/repos/aliasRepo.js"),
]);
const [auth, keyAccess, model, providers] = await Promise.all([
  load("src/sse/services/auth.js"),
  load("src/sse/services/keyAccess.js"),
  load("src/sse/services/model.js"),
  load("src/shared/constants/providers.js"),
]);
// An app import may re-patch fetch: re-arm the offline override after all imports.
globalThis.fetch = offline;

const BEARER = "Bearer ";
const KEYS = {
  plain: "test-key-only-1",
  restricted: "test-key-only-restricted",
  empty: "test-key-only-empty-allow",
  noname: "test-key-only-noname",
};
const ALLOW = ["MAINCOMBO", "alias-model", "openai/gpt-4o", "cx/gpt-5", "tavily", "maincombox", "Team"];

async function addKey(name, key, access) {
  const created = await keysRepo.createApiKey(name, "machine-f4b-test");
  await keysRepo.updateApiKey(created.id, { key, access });
}

// ---- states ----
async function seedS2() {
  await settingsRepo.updateSettings({ requireApiKey: true, ccFilterNaming: true });
  await addKey("plain", KEYS.plain, { restricted: false, allow: [] });
  await addKey("restricted", KEYS.restricted, { restricted: true, allow: ALLOW });
  await addKey("empty", KEYS.empty, { restricted: true, allow: [] });
  await addKey(null, KEYS.noname, { restricted: true, allow: ["openai/gpt-4o"] });
  await combosRepo.createCombo({ name: "MainCombo", models: ["openai/gpt-4o", "claude-sonnet-4"] });
  await combosRepo.createCombo({ name: "EmptyCombo", models: [] });
  await combosRepo.createCombo({ name: "team", models: ["cx/gpt-5"] });
  await aliasRepo.setModelAlias("alias-model", "openai/gpt-4o");
  await aliasRepo.setModelAlias("alias-object", "cx/gpt-5");
  for (const [id, type, prefix] of [
    ["node-openai", "openai-compatible", "noai"],
    ["node-anthropic", "anthropic-compatible", "nant"],
    ["node-embed", "custom-embedding", "nemb"],
    ["node-reserved", "openai-compatible", "openai"],
  ]) {
    await nodesRepo.createProviderNode({ id, type, name: id, prefix });
  }
  await connectionsRepo.createProviderConnection({
    provider: "anthropic", authType: "oauth", name: "f4b-anthropic", isActive: false,
  });
  await connectionsRepo.createProviderConnection({
    provider: "claude", authType: "oauth", name: "f4b-claude", isActive: true,
  });
}

async function seedS3() {
  await connectionsRepo.createProviderConnection({
    provider: "anthropic", authType: "oauth", name: "f4b-anthropic-2", isActive: true,
  });
}

// ---- corpus ----
const HEADER_SETS = [
  { authorization: BEARER + KEYS.plain },
  { authorization: "bearer " + KEYS.plain },
  { authorization: "Bearer" },
  { authorization: BEARER },
  { authorization: "Basic abc", "x-api-key": KEYS.plain },
  { "x-api-key": KEYS.plain },
  { "x-api-key": "" },
  { "x-goog-api-key": KEYS.restricted },
  {},
];
const URLS = [
  "http://localhost/v1/chat/completions",
  "http://localhost/v1/chat/completions?key=" + KEYS.restricted,
  "http://localhost/v1/chat/completions?key=a+b&key=c",
  "http://localhost/v1/chat/completions?key=",
];
const REQUESTED = [
  "", null, 5, ...ALLOW, "MainCombo", "maincombo", "Maincombo", "TEAM", "team",
  "codex/gpt-5", "openai/GPT-4o", "OpenAI/gpt-4o", "gpt-4o", "alias-object", "EmptyCombo",
  "noai/gpt-4o", "nant/claude", "nemb/x", "openai/x", "unknown", "tavily/x", "claude-sonnet-4",
];
const MODELS = [
  "", "gpt-4o", "GPT-4O", "gpt-5.1", "gpt-5x", "gpt-6.0", "gpt-6-mini", "gpt-daybreak-1", "gpt-reserve",
  "codex-auto-review", "codex-auto-reviewx", "o1", "o3-mini", "o4", "o2-mini", "claude-sonnet-4",
  "Claude-x", "claudex", "us.anthropic.claude", "global.xai.grok", "us.foo.claude", "eu.meta",
  "gemini-2.5", "geminix", "deepseek-chat", "deepseekchat", "llama-3", "grok-build", "alias-model",
  "alias-object", "MainCombo", "maincombo", "EmptyCombo", "team", "xmtp/foo", "xiaomi-tokenplan/foo",
  "noai/gpt", "nant/claude", "nemb/x", "openai/gpt-4o", "openai/x", "cx/gpt-5", "codex/gpt-5",
  "a/", "/a", "a//b", "unicode-模型", "constructor", "toString", "__proto__", "hasOwnProperty/x",
  "constructor/x", "__proto__/x", "toString/gpt-4o",
];

function buildCorpus() {
  const calls = [];
  const add = (name, args) => calls.push({ id: `${name}-${calls.length}`, name, args });
  add("getSettings", []);
  for (const headers of HEADER_SETS) {
    add("extractApiKey", [headers]);
    for (const url of URLS) add("extractClientApiKey", [headers, url]);
  }
  for (const key of [...Object.values(KEYS), "unknown-test-key", "", null]) add("isValidApiKey", [key]);
  const keyHeaders = [...Object.values(KEYS).map((k) => ({ authorization: BEARER + k })), { "x-api-key": "nope" }, {}];
  for (const headers of keyHeaders) {
    for (const requested of REQUESTED) add("keyAccess", [headers, URLS[0], requested]);
  }
  add("keyAccess", [{}, URLS[1], "MainCombo"]);
  add("keyAccess", [{}, URLS[1], "gpt-4o"]);
  for (const m of MODELS) {
    add("getModelInfo", [m]);
    add("getComboModels", [m]);
  }
  for (const p of ["openai", "cx", "codex", "anthropic", "claude", "cc", "gemini", "tavily", "xmtp", "el", "jina", "", "unknown"]) {
    add("resolveProviderId", [p]);
  }
  return calls;
}

// Node's `Request` normalizes header names and values: the Rust side gets exactly what the
// original reads (`Object.fromEntries(request.headers)`), as the front door hands it.
const toRequest = (headers, url) => new Request(url, { headers });
const seenHeaders = (headers, url) => Object.fromEntries(toRequest(headers, url).headers);

async function captureWarn(fn) {
  const lines = [];
  const original = console.warn;
  console.warn = (...args) => lines.push(args.join(" "));
  try {
    return { value: await fn(), lines };
  } finally {
    console.warn = original;
  }
}

async function runOriginal(call) {
  const [a, b, c] = call.args;
  switch (call.name) {
    case "getSettings":
      return settingsRepo.getSettings();
    case "extractApiKey":
      return auth.extractApiKey(toRequest(a, URLS[0]));
    case "isValidApiKey":
      return auth.isValidApiKey(a);
    case "extractClientApiKey":
      return keyAccess.extractClientApiKey(toRequest(a, b));
    case "keyAccess": {
      const { value, lines } = await captureWarn(async () => {
        const ctx = await keyAccess.getKeyAccessContext(toRequest(a, b));
        return keyAccess.enforceKeyAccess(ctx, c);
      });
      if (!value) return null;
      const body = await value.json();
      const marker = "[AUTH] ";
      const warn = lines.map((l) => l.slice(l.indexOf(marker) + marker.length)).join("\n");
      return { status: value.status, message: body.error.message, warn };
    }
    case "getModelInfo":
      return model.getModelInfo(a);
    case "getComboModels":
      return model.getComboModels(a);
    case "resolveProviderId":
      return providers.resolveProviderId(a);
    default:
      throw new Error(`unknown call ${call.name}`);
  }
}

async function originalAnswers(calls) {
  const out = [];
  for (const call of calls) {
    try {
      const ok = await runOriginal(call);
      out.push(JSON.stringify({ id: call.id, ok: ok === undefined ? null : ok }));
    } catch (error) {
      out.push(JSON.stringify({ id: call.id, err: String(error?.message ?? error) }));
    }
  }
  return out;
}

function rustAnswers(dataDir, calls, tag) {
  const corpusFile = path.join(scratch, `${tag}-corpus.jsonl`);
  const answerFile = path.join(scratch, `${tag}-rust.jsonl`);
  // The Rust side gets the headers exactly as the original's Request exposes them.
  const wire = calls.map((call) => {
    if (call.name === "extractApiKey") return { ...call, args: [seenHeaders(call.args[0], URLS[0])] };
    if (call.name === "extractClientApiKey" || call.name === "keyAccess") {
      return { ...call, args: [seenHeaders(call.args[0], call.args[1]), ...call.args.slice(1)] };
    }
    return call;
  });
  writeFileSync(corpusFile, wire.map((c) => JSON.stringify(c)).join("\n") + "\n");
  const run = spawnSync(
    "bash",
    ["rust/testkit/heavy.sh", "--", "cargo", "run", "--quiet", "--manifest-path", "rust/nr-chat-seams/Cargo.toml",
      "--example", "f4b_seams_probe", "--", dataDir, corpusFile, answerFile],
    { cwd: repo, encoding: "utf8", env: { ...process.env, HOME: realHome, DATA_DIR: dataDir } },
  );
  if (run.status !== 0) {
    console.log(`PROBE FAILED (${tag}) status ${run.status}\n${(run.stderr || run.stdout).slice(0, 1500)}`);
    process.exit(1);
  }
  return readFileSync(answerFile, "utf8").split("\n").filter(Boolean);
}

// The one documented boundary (ADR-046): a provider part that names an `Object.prototype` member
// resolves to a function or an object in the original's plain-object tables; the port answers a
// typed `unsupported:` error so the front door defers to Node. Allowed ONLY for model-string
// calls whose provider part is such a name; anything else that differs is a mismatch.
const PROTOTYPE_KEYS = Object.getOwnPropertyNames(Object.prototype);
function isDocumentedBoundary(call, rustLine) {
  if (call.name !== "getModelInfo") return false;
  const arg = call.args[0];
  if (typeof arg !== "string" || !arg.includes("/")) return false;
  if (!PROTOTYPE_KEYS.includes(arg.slice(0, arg.indexOf("/")))) return false;
  const answer = JSON.parse(rustLine);
  return typeof answer.err === "string" && answer.err.startsWith("unsupported:");
}

function compare(state, calls, node, rust, report) {
  if (node.length !== calls.length || rust.length !== calls.length) {
    report.broken.push(`${state}: corpus ${calls.length}, node ${node.length}, rust ${rust.length}`);
  }
  for (let i = 0; i < calls.length; i += 1) {
    const group = (report.groups[`${state} ${calls[i].name}`] ??= { compared: 0, mismatches: 0 });
    group.compared += 1;
    report.compared += 1;
    if (node[i] !== rust[i]) {
      if (isDocumentedBoundary(calls[i], rust[i])) {
        group.boundary = (group.boundary ?? 0) + 1;
        report.boundary.push(`${state} ${JSON.stringify(calls[i].args)} -> ${rust[i]}`);
        continue;
      }
      group.mismatches += 1;
      report.mismatches.push(`${state} ${JSON.stringify(calls[i].args)}\n  Node: ${node[i]}\n  Rust: ${rust[i]}`);
    }
  }
}

const report = { groups: {}, compared: 0, mismatches: [], broken: [], boundary: [] };
let expectedTotal = 0;
const steps = [
  ["S1", async () => settingsRepo.updateSettings({ requireApiKey: false })],
  ["S2", seedS2],
  ["S3", seedS3],
];
for (const [state, seed] of steps) {
  await seed();
  const calls = buildCorpus();
  expectedTotal += calls.length;
  const node = await originalAnswers(calls);
  // Answers are taken BEFORE the copy so that a write by a read path would show up as a diff.
  const copy = path.join(scratch, `${state}-data`);
  cpSync(process.env.DATA_DIR, copy, { recursive: true });
  let other;
  if (selftest) {
    other = await originalAnswers(calls);
  } else {
    other = rustAnswers(copy, calls, state);
  }
  compare(state, calls, node, other, report);
}

for (const [group, counts] of Object.entries(report.groups)) {
  const boundary = counts.boundary ? `, ${counts.boundary} documented boundary` : "";
  console.log(`${group}: ${counts.compared} compared, ${counts.mismatches} mismatches${boundary}`);
}
for (const line of report.boundary) console.log(`BOUNDARY ${line}`);
for (const line of report.broken) console.log(`BROKEN ${line}`);
for (const line of report.mismatches.slice(0, 15)) console.log(`MISMATCH ${line}`);
const totalsOk = report.compared === expectedTotal && report.broken.length === 0;
if (!totalsOk) console.log(`COUNT MISMATCH compared ${report.compared} of ${expectedTotal}`);
const label = selftest ? "F4b SELFTEST" : "F4b calls";
if (totalsOk && report.mismatches.length === 0) {
  console.log(`${label} ${report.compared}/${expectedTotal} PASS, ${report.boundary.length} documented boundary (scratch ${scratch})`);
  if (selftest) {
    // Mutation: one changed answer must be reported.
    const calls = buildCorpus();
    const node = await originalAnswers(calls);
    const mutated = [...node];
    mutated[3] = mutated[3].replace(/}$/, ',"mutated":true}');
    const probe = { groups: {}, compared: 0, mismatches: [], broken: [], boundary: [] };
    compare("MUT", calls, node, mutated, probe);
    const live = probe.mismatches.length === 1;
    console.log(live ? "F4b SELFTEST mutation detected (1 mismatch)" : "F4b SELFTEST mutation NOT detected");
    process.exit(live ? 0 : 1);
  }
  process.exit(0);
}
console.log(`${label} RED: ${report.mismatches.length} mismatches of ${report.compared} (scratch ${scratch})`);
process.exit(1);
