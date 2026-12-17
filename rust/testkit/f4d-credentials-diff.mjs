// F4d differential contract: credential selection from src/sse/services/auth.js:32-267.
// State is seeded through the original SQLite repositories. The clock is FROZEN on the Node
// side (every Date.now()/new Date() returns FAKE_NOW, installed before any src/ import) and the
// same instant is handed to the probe as its 4th argv, where it pins both the db layer
// (nr_db FakeClock) and the shared model-lock ports (RUST_ANYTHING_NOW_MS). Lock activity, the
// earliest-expiry pick, retryAfterHuman and every observable mutation stamp (lastUsedAt,
// updatedAt) are therefore byte-comparable: nothing compared here still reads a wall clock, so
// no field is stripped on either side.
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error("Usage: node --import ./d1-loader-register.mjs f4d-credentials-diff.mjs [--selftest]");
  process.exit(2);
}
const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const scratch = mkdtempSync(path.join(scratchRoot, "f4d-credentials-"));
const realHome = process.env.HOME;
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
globalThis.fetch = () => Promise.reject(new Error("offline"));

// Frozen clock, installed before any src/ module loads (the F4f pattern): January 2027, so the
// seeded locks are active on both sides regardless of the real date.
const FAKE_NOW = Date.UTC(2027, 0, 10, 12, 0, 0);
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
globalThis.fetch = () => Promise.reject(new Error("offline"));

const future = new Date(FAKE_NOW + 3_600_000).toISOString();
// 90.5s after the pin: formatRetryAfter's Math.ceil gives 91s → "reset after 1m 31s", while a
// whole-second truncation of the same diff gives "reset after 1m 30s" — the byte comparison on
// retryAfterHuman must see that difference. laterIso feeds the earliest-expiry pick.
const ceilIso = new Date(FAKE_NOW + 90_500).toISOString();
const laterIso = new Date(FAKE_NOW + 7_200_000).toISOString();
const add = async (provider, id, extra = {}) => {
  const row = await connectionsRepo.createProviderConnection({
    id, provider, authType: "oauth", name: `f4d-${id}`, accessToken: `fake-token-${id}`,
    isActive: true, priority: extra.priority, providerSpecificData: extra.providerSpecificData,
  });
  if (extra.patch) await connectionsRepo.updateProviderConnection(row.id, extra.patch);
  return row.id;
};
const call = (id, provider, exclude = null, model = null, options = {}) => ({
  id, provider, exclude, model, options,
});
const scenarios = [];
async function seed() {
  await settingsRepo.updateSettings({ fallbackStrategy: "fill-first", stickyRoundRobinLimit: 3, providerStrategies: {} });
  const fillLow = await add("f4d-fill", "fill-low", { priority: 2 });
  const fillFirst = await add("f4d-fill", "fill-first", { priority: 1 });
  const excludeA = await add("f4d-exclude", "exclude-a", { priority: 1 });
  await add("f4d-exclude", "exclude-b", { priority: 2 });
  await add("f4d-lock", "lock-a", { patch: { modelLock_probe: future, lastError: "fake-lock", errorCode: 429 } });
  await add("f4d-lock", "lock-b", { priority: 2 });
  await add("f4d-auth", "auth-oauth", { priority: 1 });
  const authApi = await add("f4d-auth", "auth-api", { priority: 2 });
  await connectionsRepo.updateProviderConnection(authApi, { authType: "apikey" });
  await add("f4d-preferred", "preferred-a", { priority: 1 });
  const preferredB = await add("f4d-preferred", "preferred-b", { priority: 2 });
  await add("kilocode", "kc-a", { priority: 1 });
  await add("f4d-rr", "rr-a", { priority: 1 });
  await add("f4d-rr", "rr-b", { priority: 2 });
  void fillLow;
  void fillFirst;
  await settingsRepo.updateSettings({ providerStrategies: { "f4d-rr": { fallbackStrategy: "round-robin", stickyRoundRobinLimit: 2 } } });
  await add("f4d-rate", "rate-a", { priority: 1, patch: { modelLock_probe: future, lastError: "fake-rate", errorCode: 429 } });
  await add("f4d-rate", "rate-b", { priority: 2, patch: { modelLock_probe: future, lastError: "fake-rate-2", errorCode: 429 } });
  await add("f4d-alias", "alias-a", { priority: 1 });
  // ceil-a carries the LATER lock and ceil-b the 90.5s one, so the earliest-expiry pick must
  // cross connections (and lockedConns[0] stays ceil-a for the error fields).
  await add("f4d-ceil", "ceil-a", { priority: 1, patch: { modelLock_probe: laterIso, lastError: "fake-ceil", errorCode: 429 } });
  await add("f4d-ceil", "ceil-b", { priority: 2, patch: { modelLock_probe: ceilIso } });
  await add("f4d-alllock", "all-a", { priority: 1, patch: { modelLock___all: ceilIso, lastError: "fake-all", errorCode: 429 } });
  scenarios.push(
    call("no-active", "f4d-none"),
    call("fill-first", "f4d-fill"),
    call("explicit-exclude", "f4d-exclude", excludeA),
    call("model-lock", "f4d-lock", null, "probe"),
    call("required-auth", "f4d-auth", null, null, { authType: "apikey" }),
    call("preferred-id", "f4d-preferred", null, null, { preferredConnectionId: preferredB }),
    call("round-robin-initial", "f4d-rr"),
    call("round-robin-sticky", "f4d-rr"),
    call("round-robin-rotates-at-sticky-limit", "f4d-rr"),
    call("all-rate-limited", "f4d-rate", null, "probe"),
    call("no-auth", "mimo-free"),
    call("provider-alias", "kc"),
    call("ceil-retry-after", "f4d-ceil", null, "probe"),
    call("all-lock-no-model", "f4d-alllock"),
  );
}
await seed();
// Round-robin scenarios WRITE, so copy for Rust BEFORE Node runs; Node then mutates only its
// own copy while the probe replays the same corpus against the seeded state.
const rustDataDir = path.join(scratch, "data-copy");
cpSync(process.env.DATA_DIR, rustDataDir, { recursive: true });

async function originalAnswers() {
  const out = [];
  for (const item of scenarios) {
    try {
      const value = await auth.getProviderCredentials(item.provider, item.exclude, item.model, item.options);
      out.push(JSON.stringify({ id: item.id, ok: value === undefined ? null : value }));
    } catch (error) {
      out.push(JSON.stringify({ id: item.id, err: String(error?.message ?? error) }));
    }
  }
  return out;
}
function rustAnswers(dataDir) {
  const corpus = path.join(scratch, "corpus.jsonl");
  const answer = path.join(scratch, "rust.jsonl");
  writeFileSync(corpus, scenarios.map((x) => JSON.stringify(x)).join("\n") + "\n");
  const run = spawnSync("cargo", ["run", "--quiet", "--manifest-path", "rust/nr-chat-seams/Cargo.toml", "--example", "f4d_credentials_probe", "--", dataDir, corpus, answer, String(FAKE_NOW)], { cwd: repo, encoding: "utf8", env: { ...process.env, HOME: realHome, DATA_DIR: dataDir } });
  if (run.status !== 0) throw new Error(`Rust probe failed (${run.status})\n${run.stderr || run.stdout}`);
  return readFileSync(answer, "utf8").split("\n").filter(Boolean);
}
// Deliberately NO field stripping: under the two-sided pin nothing observable is volatile. The
// service stamps lastUsedAt from the pinned instant, both repo layers stamp updatedAt from the
// same FakeClock/FrozenDate instant, and retryAfter/retryAfterHuman are contract — a raw byte
// compare on whole rows.
const node = await originalAnswers();
if (process.argv.includes("--selftest")) {
  const mutated = [...node];
  mutated[0] = mutated[0].replace(/}$/, ',"mutated":true}');
  const mismatches = node.filter((line, i) => line !== mutated[i]).length;
  console.log(mismatches === 1 ? "F4d SELFTEST PASS (1 mutation mismatch detected)" : `F4d SELFTEST mutation NOT detected (${mismatches})`);
  process.exit(mismatches === 1 ? 0 : 1);
}
const rust = rustAnswers(rustDataDir);
const mismatches = [];
for (let i = 0; i < scenarios.length; i += 1) {
  if (node[i] !== rust[i]) {
    mismatches.push({ id: scenarios[i].id, Node: node[i], Rust: rust[i] });
  }
}
if (!mismatches.length && node.length === scenarios.length && rust.length === scenarios.length) {
  console.log(`F4d calls ${node.length}/${node.length} PASS (scratch ${scratch})`);
  process.exit(0);
}
console.log(`F4d RED: ${mismatches.length} mismatches of ${scenarios.length} (the port still diverges)`);
for (const row of mismatches.slice(0, 15)) console.log(`DIFF ${row.id} Node=${row.Node} Rust=${row.Rust}`);
process.exit(1);
