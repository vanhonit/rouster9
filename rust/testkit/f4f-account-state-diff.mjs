// F4f differential contract: markAccountUnavailable + clearAccountError (src/sse/services/auth.js:269-379).
// State is seeded through the original SQLite repositories; the Rust probe is deliberately NOT_PORTED.
// The clock is FROZEN on the Node side (every Date.now()/new Date() returns FAKE_NOW) and the same
// instant is handed to the probe as its 4th argv, so cooldownMs, modelLock_* expiry ISO strings and
// the github next-UTC-month boundary are byte-comparable. Only the wall-clock mutation stamps the
// repos rewrite on every write (lastErrorAt, updatedAt) are normalized to "<ISO>"; null stays null,
// so "field was cleared" still differs from "field was stamped".
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error("Usage: node --import ./d1-loader-register.mjs f4f-account-state-diff.mjs [--selftest]");
  process.exit(2);
}
const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const scratch = mkdtempSync(path.join(scratchRoot, "f4f-account-state-"));
const realHome = process.env.HOME;
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
globalThis.fetch = () => Promise.reject(new Error("offline network blocked by F4f"));

// Frozen clock, installed before any src/ module loads: mid-UTC-month December 2026, so the github
// monthly reset (Date.UTC(year, month+1, 1)) is a fixed 2027-01-01 boundary no tick can cross.
const FAKE_NOW = Date.UTC(2026, 11, 10, 12, 0, 0);
const RealDate = Date;
class FrozenDate extends RealDate {
  constructor(...args) {
    if (args.length === 0) super(FAKE_NOW);
    else super(...args);
  }
  static now() { return FAKE_NOW; }
}
globalThis.Date = FrozenDate;

const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const driver = await load("src/lib/db/driver.js");
await driver.getAdapter();
const [settingsRepo, connectionsRepo, auth] = await Promise.all([
  load("src/lib/db/repos/settingsRepo.js"),
  load("src/lib/db/repos/connectionsRepo.js"),
  load("src/sse/services/auth.js"),
]);
globalThis.fetch = () => Promise.reject(new Error("offline network blocked by F4f"));

const past = new Date(FAKE_NOW - 60_000).toISOString();
const future = new Date(FAKE_NOW + 3_600_000).toISOString();
const seeded = {};
async function add(id, provider, patch = {}) {
  const row = await connectionsRepo.createProviderConnection({
    id, provider, authType: "oauth", name: `f4f-${id}`, accessToken: `fake-token-${id}`, isActive: true,
  });
  if (Object.keys(patch).length) await connectionsRepo.updateProviderConnection(row.id, patch);
  seeded[id] = row.id;
  return row.id;
}
async function seed() {
  await settingsRepo.updateSettings({ fallbackStrategy: "fill-first", stickyRoundRobinLimit: 3, providerStrategies: {} });
  await add("mark-a", "f4f-mark", { backoffLevel: 0 });
  await add("mark-b", "f4f-mark", { backoffLevel: 0 });
  await add("mark-c", "f4f-mark", { backoffLevel: 0, lastError: "seed-marker", errorCode: 500 });
  await add("reset-a", "f4f-reset", { backoffLevel: 0 });
  await add("reset-claude", "claude", { backoffLevel: 0 });
  await add("github-a", "github", { backoffLevel: 0 });
  await add("clear-clean", "f4f-clear", {});
  await add("clear-reset", "f4f-clear", {
    modelLock_m1: past, modelLock_m2: past, testStatus: "unavailable",
    lastError: "seeded boom", errorCode: 429, lastErrorAt: past, backoffLevel: 3,
  });
  await add("clear-keep", "f4f-clear", {
    modelLock_m2: future, modelLock_m3: future, testStatus: "unavailable",
    lastError: "seeded boom", errorCode: 429, backoffLevel: 2,
  });
}
await seed();

const cases = [
  // (1) noauth short-circuits before any repo call: shouldFallback false, no row exists to write.
  { id: "mark-noauth-writes-nothing", calls: [{ fn: "mark", connectionId: "noauth", status: 429, errorText: "rate limit exceeded", provider: "f4f-mark", model: "gpt-4", resetsAtMs: null }] },
  // (2) first 429: "rate limit" text rule, backoff level 0 -> 1, cooldown 2000ms, locks modelLock_gpt-4.
  { id: "mark-429-locks-model", calls: [{ fn: "mark", connectionId: seeded["mark-a"], status: 429, errorText: "Rate limit exceeded, slow down", provider: "f4f-mark", model: "gpt-4", resetsAtMs: null }] },
  // (3) second 429: reads backoffLevel 1 from the DB, checkFallbackError raises to 2, cooldown 4000ms.
  { id: "mark-second-429-raises-backoff", calls: [
    { fn: "mark", connectionId: seeded["mark-b"], status: 429, errorText: "Rate limit exceeded, slow down", provider: "f4f-mark", model: "gpt-4", resetsAtMs: null },
    { fn: "mark", connectionId: seeded["mark-b"], status: 429, errorText: "Rate limit exceeded, slow down", provider: "f4f-mark", model: "gpt-4", resetsAtMs: null },
  ] },
  // (4) 400 matches no rule -> requestScoped (checkFallbackError shouldFallback false) -> early return, seeded error marker untouched.
  { id: "mark-request-scoped-400-writes-nothing", calls: [{ fn: "mark", connectionId: seeded["mark-c"], status: 400, errorText: "context length exceeded", provider: "f4f-mark", model: "gpt-4", resetsAtMs: null }] },
  // (5) resetsAtMs in the future: non-claude capped at MAX_RATE_LIMIT_COOLDOWN_MS (30min), claude gets the full window.
  { id: "resets-at-caps-unless-claude", calls: [
    { fn: "mark", connectionId: seeded["reset-a"], status: 429, errorText: "usage limit reached", provider: "f4f-reset", model: "gpt-4", resetsAtMs: FAKE_NOW + 7_200_000 },
    { fn: "mark", connectionId: seeded["reset-claude"], status: 429, errorText: "usage limit reached", provider: "claude", model: "gpt-4", resetsAtMs: FAKE_NOW + 7_200_000 },
  ] },
  // (6) github 402 + monthly-limit text: account-wide modelLock___all until the next UTC month, backoffLevel reset to 0.
  { id: "github-402-monthly-locks-all", calls: [{ fn: "mark", connectionId: seeded["github-a"], status: 402, errorText: "You've reached your additional usage limit for your plan. Your limit will reset on January 1.", provider: "github", model: "claude-sonnet-4", resetsAtMs: null }] },
  // (7) clear on a clean row: no testStatus, no lastError, no locks -> return without writing (_connection wrapper shape).
  { id: "clear-clean-row-no-write", calls: [{ fn: "clear", connectionId: seeded["clear-clean"], model: "m1", wrap: true }] },
  // (8) clear succeeded model's lock + expired other lock, no active lock remains -> testStatus active, error fields nulled.
  { id: "clear-resets-when-no-active-lock", calls: [{ fn: "clear", connectionId: seeded["clear-reset"], model: "m2" }] },
  // (9) clear succeeded model's lock while another model's lock is still active -> only the cleared key is nulled, error state kept.
  { id: "clear-keeps-error-when-other-lock-active", calls: [{ fn: "clear", connectionId: seeded["clear-keep"], model: "m2" }] },
];

// Wall-clock mutation stamps the repos rewrite on every write; a string becomes "<ISO>", null
// (cleared field) is preserved. modelLock_* expiry values and cooldownMs stay byte-compared.
const normalize = (value) => {
  if (Array.isArray(value)) return value.map(normalize);
  if (!value || typeof value !== "object") return value;
  const copy = {};
  for (const [key, child] of Object.entries(value)) {
    if ((key === "lastErrorAt" || key === "updatedAt") && typeof child === "string") copy[key] = "<ISO>";
    else copy[key] = normalize(child);
  }
  return copy;
};

async function originalAnswers() {
  const out = [];
  for (const item of cases) {
    const calls = [];
    for (const step of item.calls) {
      const lines = [];
      const origError = console.error;
      const origWarn = console.warn;
      // log.warn's `[HH:MM:SS]` prefix comes from logger.js formatTime() in local time — wall
      // clock, not contract. Strip it; the message content (lock key, seconds, status) stays.
      const capture = (...a) => lines.push(a.map(String).join(" ").replace(/^\[\d{2}:\d{2}:\d{2}\] /, ""));
      console.error = capture;
      console.warn = capture;
      let entry;
      try {
        let result;
        if (step.fn === "mark") {
          result = await auth.markAccountUnavailable(step.connectionId, step.status, step.errorText, step.provider, step.model, step.resetsAtMs ?? null);
        } else {
          const row = await connectionsRepo.getProviderConnectionById(step.connectionId);
          const current = step.wrap ? { _connection: row } : row;
          result = await auth.clearAccountError(step.connectionId, current, step.model ?? null);
        }
        entry = { result: result === undefined ? null : result };
      } catch (error) {
        entry = { err: String(error?.message ?? error) };
      } finally {
        console.error = origError;
        console.warn = origWarn;
      }
      entry.console = lines;
      entry.db = normalize(await connectionsRepo.getProviderConnectionById(step.connectionId));
      calls.push(entry);
    }
    out.push(JSON.stringify({ id: item.id, calls }));
  }
  return out;
}

function rustAnswers(dataDir) {
  const corpus = path.join(scratch, "corpus.jsonl");
  const answer = path.join(scratch, "rust.jsonl");
  writeFileSync(corpus, cases.map((x) => JSON.stringify(x)).join("\n") + "\n");
  const run = spawnSync("cargo", ["run", "--quiet", "--manifest-path", "rust/nr-chat-seams/Cargo.toml", "--example", "f4f_account_state_probe", "--", dataDir, corpus, answer, String(FAKE_NOW)], { cwd: repo, encoding: "utf8", env: { ...process.env, HOME: realHome, DATA_DIR: dataDir } });
  // Exit 3 plus one answer row per case is the NOT_PORTED handshake (same contract as F4e).
  if (run.status !== 3) throw new Error(`Rust probe did not return the exit-3 handshake (${run.status})\n${run.stderr || run.stdout}`);
  const rows = readFileSync(answer, "utf8").split("\n").filter(Boolean);
  if (rows.length !== cases.length) throw new Error(`F4f handshake broken: probe wrote ${rows.length} rows for ${cases.length} cases`);
  return rows;
}

// Every case WRITES: the Rust side must start from the seeded state, so copy BEFORE Node runs.
const rustDataDir = path.join(scratch, "data-copy");
cpSync(process.env.DATA_DIR, rustDataDir, { recursive: true });
const node = await originalAnswers();
if (process.argv.includes("--selftest")) {
  const mutated = [...node];
  mutated[0] = mutated[0].replace(/}$/, ',"mutated":true}');
  const mismatches = node.filter((line, index) => line !== mutated[index]).length;
  console.log(mismatches === 1 ? "F4f SELFTEST PASS (1 mutation mismatch detected)" : `F4f SELFTEST mutation NOT detected (${mismatches})`);
  process.exit(mismatches === 1 ? 0 : 1);
}
// The comparator owns the wall-clock normalization for BOTH sides; the probe emits raw rows.
const normalizeRow = (line) => {
  try { return JSON.stringify(normalize(JSON.parse(line))); } catch { return line; }
};
const rust = rustAnswers(rustDataDir).map(normalizeRow);
const mismatches = [];
for (let i = 0; i < cases.length; i += 1) {
  if (node[i] !== rust[i]) mismatches.push({ id: cases[i].id, Node: node[i], Rust: rust[i] });
}
if (!mismatches.length) {
  console.log(`F4f cases ${cases.length}/${cases.length} PASS (scratch ${scratch})`);
  process.exit(0);
}
console.log(`F4f RED: ${mismatches.length} mismatches of ${cases.length} (expected while Rust is NOT_PORTED)`);
for (const row of mismatches.slice(0, 9)) console.log(`DIFF ${row.id} Node=${row.Node} Rust=${row.Rust}`);
process.exit(1);
