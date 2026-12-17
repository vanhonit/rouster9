// F4e differential contract: checkAndRefreshToken between credential selection and ChatCore.
// SQLite is seeded through original repositories; refresh network is replaced by a recording loader seam.
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("f4e-loader-register"))) {
  console.error("Usage: node --import ./f4e-token-refresh-loader.mjs f4e-token-refresh-diff.mjs [--selftest]");
  process.exit(2);
}
const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const scratch = mkdtempSync(path.join(scratchRoot, "f4e-refresh-"));
const realHome = process.env.HOME;
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
globalThis.fetch = () => Promise.reject(new Error("offline network blocked by F4e"));
const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const driver = await load("src/lib/db/driver.js");
await driver.getAdapter();
const [connectionsRepo, tokenRefresh, seam] = await Promise.all([
  load("src/lib/db/repos/connectionsRepo.js"),
  load("src/sse/services/tokenRefresh.js"),
  load("rust/testkit/f4e-shared.mjs"),
]);
globalThis.fetch = () => Promise.reject(new Error("offline network blocked by F4e"));

const now = Date.now();
const iso = (ms) => new Date(now + ms).toISOString();
const seeded = {};
async function add(id, provider, patch = {}) {
  const row = await connectionsRepo.createProviderConnection({
    id, provider, authType: patch.authType || "oauth", name: `f4e-${id}`,
    accessToken: `fake-access-${id}`, refreshToken: `fake-refresh-${id}`,
    expiresAt: patch.expiresAt || iso(3600_000), isActive: true,
    providerSpecificData: patch.providerSpecificData || {},
  });
  if (patch.update) await connectionsRepo.updateProviderConnection(row.id, patch.update);
  seeded[id] = row.id;
  return row.id;
}
await add("safe", "claude");
await add("near", "claude", { expiresAt: iso(1_000) });
await add("failure", "nous", { expiresAt: iso(1_000) });
await add("github", "github", { expiresAt: iso(1_000), providerSpecificData: { copilotToken: "fake-old-copilot", copilotTokenExpiresAt: Math.floor((now - 1_000) / 1000) } });
await add("apikey", "openai", { authType: "apikey", expiresAt: iso(1_000), update: { apiKey: "fake-api-key" } });
await add("writeback", "claude", { expiresAt: iso(1_000), providerSpecificData: { keep: "yes" } });

const cases = [
  { id: "no-refresh", provider: "claude", connectionId: seeded.safe, credentials: { connectionId: seeded.safe, accessToken: "fake-access-safe", refreshToken: "fake-refresh-safe", expiresAt: iso(3600_000) }, refreshSteps: [] },
  { id: "near-expiry-success", provider: "claude", connectionId: seeded.near, credentials: { connectionId: seeded.near, accessToken: "fake-access-near", refreshToken: "fake-refresh-near", expiresAt: iso(1_000) }, refreshSteps: [{ result: { accessToken: "fake-new-access", refreshToken: "fake-new-refresh", expiresIn: 3600, providerSpecificData: { marker: "fake" } } }] },
  { id: "refresh-failure-keeps-creds", provider: "nous", connectionId: seeded.failure, credentials: { connectionId: seeded.failure, accessToken: "fake-access-failure", refreshToken: "fake-refresh-failure", expiresAt: iso(1_000) }, refreshSteps: [{ throw: true, message: "offline refresh failure" }] },
  { id: "github-copilot-branch", provider: "github", connectionId: seeded.github, credentials: { connectionId: seeded.github, accessToken: "fake-access-github", refreshToken: "fake-refresh-github", expiresAt: iso(3600_000), providerSpecificData: { copilotToken: "fake-old-copilot", copilotTokenExpiresAt: 1 } }, refreshSteps: [], copilotSteps: [{ result: { token: "fake-new-copilot", expiresAt: 20991231 } }] },
  { id: "apikey-provider-no-refresh-token", provider: "openai", connectionId: seeded.apikey, credentials: { connectionId: seeded.apikey, apiKey: "fake-api-key", expiresAt: iso(3600_000) }, refreshSteps: [] },
  { id: "writeback-shape", provider: "claude", connectionId: seeded.writeback, credentials: { connectionId: seeded.writeback, accessToken: "fake-access-writeback", refreshToken: "fake-refresh-writeback", expiresAt: iso(1_000), providerSpecificData: { keep: "yes" } }, refreshSteps: [{ result: { accessToken: "fake-new-writeback", expiresAt: iso(7200_000), idToken: "fake-id-token", providerSpecificData: { added: "yes" } } }] },
];

function scrub(value) {
  if (Array.isArray(value)) return value.map(scrub);
  if (!value || typeof value !== "object") return value;
  const out = {};
  for (const [key, child] of Object.entries(value)) {
    if (["lastRefreshAt", "updatedAt", "lastUsedAt", "expiresAt"].includes(key)) continue;
    out[key] = scrub(child);
  }
  return out;
}
async function originalAnswers() {
  const out = [];
  for (const item of cases) {
    seam.reset(item);
    try {
      const value = await tokenRefresh.checkAndRefreshToken(item.provider, item.credentials);
      const db = await connectionsRepo.getProviderConnectionById(item.connectionId);
      out.push(JSON.stringify({ id: item.id, ok: scrub(value), db: scrub(db), calls: seam.rows }));
    } catch (error) {
      out.push(JSON.stringify({ id: item.id, err: String(error?.message ?? error), calls: seam.rows }));
    }
  }
  return out;
}
function rustAnswers(dataDir) {
  const corpus = path.join(scratch, "corpus.jsonl");
  const answer = path.join(scratch, "rust.jsonl");
  writeFileSync(corpus, cases.map((x) => JSON.stringify(x)).join("\n") + "\n");
  const run = spawnSync("cargo", ["run", "--quiet", "--manifest-path", "rust/nr-chat-seams/Cargo.toml", "--example", "f4e_token_refresh_probe", "--", dataDir, corpus, answer], { cwd: repo, encoding: "utf8", env: { ...process.env, HOME: realHome, DATA_DIR: dataDir } });
  if (run.status !== 3) throw new Error(`Rust probe did not return explicit NOT_PORTED exit 3 (${run.status})\n${run.stderr || run.stdout}`);
  return readFileSync(answer, "utf8").split("\n").filter(Boolean);
}
// Cases WRITE (refreshed tokens): Rust must start from the seeded state, so copy BEFORE Node runs,
// or the db read-back would match even when the Rust side writes nothing.
const copy = path.join(scratch, "data-copy");
cpSync(process.env.DATA_DIR, copy, { recursive: true });
const node = await originalAnswers();
if (process.argv.includes("--selftest")) {
  const mutated = [...node];
  mutated[0] = mutated[0].replace(/}$/, ',"mutated":true}');
  const mismatches = node.filter((line, index) => line !== mutated[index]).length;
  console.log(mismatches === 1 ? "F4e SELFTEST PASS (1 mutation mismatch detected)" : `F4e SELFTEST mutation NOT detected (${mismatches})`);
  process.exit(mismatches === 1 ? 0 : 1);
}
const rust = rustAnswers(copy);
const mismatchIndexes = node.map((line, index) => (line !== rust[index] ? index : -1)).filter((index) => index >= 0);
if (!mismatchIndexes.length && node.length === cases.length && rust.length === cases.length) {
  console.log(`F4e cases ${cases.length}/${cases.length} PASS (scratch ${scratch})`);
  process.exit(0);
}
console.log(`F4e RED: ${mismatchIndexes.length} mismatches of ${cases.length}`);
for (const i of mismatchIndexes) console.log(`DIFF ${cases[i].id} Node=${node[i]} Rust=${rust[i]}`);
process.exit(1);
