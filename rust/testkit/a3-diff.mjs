// A3 differential harness: runs the ORIGINAL DB layer (Node, driver instrumented) and the Rust
// port (rust/nr-db) over the same op list, each in its own sandbox, and compares:
//   results   one line per op (return value or error),
//   trace     every adapter call with its parameters and result, plus console lines,
//   dump      the logical content of data.sqlite afterwards,
//   backups   the backup folders (names, and the content of each data.sqlite).
// Scenario data is fake (no credential, no real id). Paths are normalized to <ROOT>, UUIDs to
// <uuid-N> by order of first appearance.
//
// Usage: node rust/testkit/a3-diff.mjs [--selftest] [--only <scenario>] [--runtime production] [--keep] [--list]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { DatabaseSync } from "node:sqlite";
import { loadScenarioFiles } from "./a3-scenarios/_load.mjs";
import { makeNormaliser } from "./a3-norm.mjs";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratch = "/Users/honnguyen/.hermes/cache/scratch/a3-diff";
const args = process.argv.slice(2);
const selftest = args.includes("--selftest");
const keep = args.includes("--keep");
const only = args.includes("--only") ? args[args.indexOf("--only") + 1] : null;
const listOnly = args.includes("--list");
const production = args.includes("--runtime") && args[args.indexOf("--runtime") + 1] === "production";

// ---------------------------------------------------------------- op lists
const MIGRATION_OPS = [{ call: "init" }, { call: "advance", args: [6000] }, { call: "dump" }];

const CRUD_OPS = [
  { call: "init" },
  { call: "getSettings", as: "s0" },
  { call: "updateSettings", args: [{ cloudEnabled: true, requireApiKey: false, customPrompt: "x" }], as: "s1" },
  { call: "isCloudEnabled" },
  { call: "getCloudUrl" },
  { call: "exportSettings" },
  { call: "mergeWithDefaults", args: [{ outboundProxyUrl: " http://p:1 " }] },
  { call: "mergeWithDefaults", args: [{ capacityAdapter: { vision: { enabled: true, models: ["oc/mimo-v2.5-free", "b"] } } }] },
  { call: "mergeWithDefaults", args: [null] },

  { call: "createProviderConnection", args: [{ provider: "p1", authType: "oauth", email: "a@x.io", providerSpecificData: { username: "u1" } }], as: "c1" },
  { call: "createProviderConnection", args: [{ provider: "p1", authType: "oauth", email: "a@x.io", providerSpecificData: { username: "u2" } }], as: "c2" },
  { call: "createProviderConnection", args: [{ provider: "p1", authType: "oauth", email: "a@x.io", providerSpecificData: { username: "u1" }, testStatus: "active", lastError: "e", extra: 1 }], as: "c3" },
  { call: "createProviderConnection", args: [{ provider: "p1", authType: "apikey", name: "K1", apiKey: "sk-1", priority: 0 }], as: "k1" },
  { call: "createProviderConnection", args: [{ provider: "p1", authType: "apikey", name: "K1", apiKey: "sk-2" }] },
  { call: "createProviderConnection", args: [{ provider: "p1", authType: "apikey", name: "K1", apiKey: "sk-3", allowOverwrite: false }] },
  { call: "createProviderConnection", args: [{ provider: "p1", authType: "apikey", name: "K1", apiKey: "sk-4", allowOverwrite: true, isActive: false }], as: "k1b" },
  { call: "createProviderConnection", args: [{ provider: "codex", authType: "oauth", email: "z@x.io", providerSpecificData: { chatgptAccountId: "w1" } }], as: "cx" },
  { call: "createProviderConnection", args: [{ provider: "github", authType: "oauth", email: "g@x.io", providerSpecificData: { githubLogin: "gh" } }], as: "gh" },
  { call: "createProviderConnection", args: [{ provider: "p2", authType: "access_token", accessToken: "t" }], as: "at" },
  { call: "createProviderConnection", args: [{}] },
  { call: "getProviderConnections" },
  { call: "getProviderConnections", args: [{ provider: "p1" }] },
  { call: "getProviderConnections", args: [{ isActive: false }] },
  { call: "getProviderConnections", args: [null] },
  { call: "getProviderConnectionById", args: ["$c1.id"] },
  { call: "getProviderConnectionById", args: ["nope"] },
  { call: "updateProviderConnection", args: ["$c1.id", { priority: 1, testStatus: "active", providerSpecificData: { username: "u1", chatgptAccountId: "w9" } }] },
  { call: "updateProviderConnection", args: ["$c2.id", { priority: 2, modelLock_x: 1 }] },
  { call: "updateProviderConnection", args: ["$k1b.id", { isActive: true, apiKey: "sk-9" }] },
  { call: "updateProviderConnection", args: ["nope", { priority: 5 }] },
  { call: "reorderProviderConnections", args: ["p1"] },
  { call: "getProviderConnections", args: [{ provider: "p1" }] },
  { call: "deleteProviderConnection", args: ["$c2.id"] },
  { call: "deleteProviderConnection", args: ["nope"] },
  { call: "cleanupProviderConnections" },

  { call: "createProviderNode", args: [{ type: "custom", name: "N1", prefix: "n1", apiType: "openai", baseUrl: "http://h" }], as: "n1" },
  { call: "createProviderNode", args: [{ id: "node-fixed", type: "custom", name: "N2", prefix: "n2", apiType: "anthropic", baseUrl: "http://h2", extra: { a: 1 } }], as: "n2" },
  { call: "addCustomModel", args: [{ providerAlias: "$n2.id", id: "m1", name: "M1", caps: { vision: true } }] },
  { call: "getProviderNodes" },
  { call: "getProviderNodes", args: [{ type: "custom" }] },
  { call: "getProviderNodes", args: [null] },
  { call: "getProviderNodeById", args: ["node-fixed"] },
  { call: "updateProviderNode", args: ["$n1.id", { name: "N1b", baseUrl: "http://h9" }] },
  { call: "updateProviderNode", args: ["nope", { name: "x" }] },
  { call: "deleteProviderNode", args: ["$n2.id"] },
  { call: "deleteProviderNode", args: ["nope"] },
  { call: "getCustomModels" },

  { call: "createProxyPool", args: [{ name: "P1", proxyUrl: "http://proxy:1" }], as: "pp1" },
  { call: "createProxyPool", args: [{ name: "P2", proxyUrl: "http://proxy:2", type: "socks5", isActive: false, strictProxy: true, testStatus: "ok" }], as: "pp2" },
  { call: "getProxyPools" },
  { call: "getProxyPools", args: [{ isActive: false }] },
  { call: "getProxyPools", args: [{ testStatus: "ok" }] },
  { call: "getProxyPoolById", args: ["$pp1.id"] },
  { call: "updateProxyPool", args: ["$pp1.id", { proxyUrl: "http://proxy:9", testStatus: "fail" }] },
  { call: "updateProxyPool", args: ["nope", { name: "x" }] },
  { call: "deleteProxyPool", args: ["$pp2.id"] },
  { call: "deleteProxyPool", args: ["nope"] },

  { call: "createApiKey", args: ["A", "machine-1"], as: "a1" },
  { call: "createApiKey", args: ["B", "machine-2"], as: "a2" },
  { call: "createApiKey", args: ["C", ""] },
  { call: "createApiKey", args: [null, "machine-3"], as: "a3" },
  { call: "getApiKeys" },
  { call: "getApiKeyById", args: ["$a1.id"] },
  { call: "getApiKeyByKey", args: ["$a2.key"] },
  { call: "getApiKeyByKey", args: [""] },
  { call: "getApiKeyByKey", args: [null] },
  { call: "validateApiKey", args: ["$a1.key"] },
  { call: "updateApiKey", args: ["$a1.id", { name: "A2", isActive: false, access: { restricted: true, allow: [" M1 ", "m2", "m2", ""] } }] },
  { call: "updateApiKey", args: ["$a2.id", { access: { restricted: false } }] },
  { call: "updateApiKey", args: ["nope", { name: "x" }] },
  { call: "getApiKeyById", args: ["$a1.id"] },
  { call: "validateApiKey", args: ["$a1.key"] },
  { call: "deleteApiKey", args: ["$a3.id"] },
  { call: "deleteApiKey", args: ["nope"] },

  { call: "createCombo", args: [{ name: "C1", models: ["a", "b"] }], as: "cb1" },
  { call: "createCombo", args: [{ name: "C2", kind: "fallback", models: [{ provider: "p1", model: "m" }] }], as: "cb2" },
  { call: "createCombo", args: [{ name: "C1" }] },
  { call: "getCombos" },
  { call: "getComboById", args: ["$cb1.id"] },
  { call: "getComboByName", args: ["C2"] },
  { call: "getComboByName", args: ["zzz"] },
  { call: "updateCombo", args: ["$cb1.id", { name: "C1b", kind: "prio", models: ["c"] }] },
  { call: "updateCombo", args: ["$cb2.id", { models: null }] },
  { call: "updateCombo", args: ["nope", { name: "x" }] },
  { call: "deleteCombo", args: ["$cb2.id"] },
  { call: "deleteCombo", args: ["nope"] },

  { call: "getModelAliases" },
  { call: "setModelAlias", args: ["al", "prov/model"] },
  { call: "setModelAlias", args: ["al2", { a: 1 }] },
  { call: "getModelAliases" },
  { call: "deleteModelAlias", args: ["al2"] },
  { call: "addCustomModel", args: [{ providerAlias: "p1", id: "m1", type: "llm", name: "M1", caps: { vision: true }, transport: { t: 1 }, upstreamModelId: "  up-1 " }] },
  { call: "addCustomModel", args: [{ providerAlias: "p1", id: "m1", type: "llm", name: "M1b", upstreamModelId: "  " }] },
  { call: "addCustomModel", args: [{ providerAlias: "p1", id: "m2" }] },
  { call: "addCustomModel", args: [{ providerAlias: "p1", id: "m3", type: "embed" }] },
  { call: "getCustomModels" },
  { call: "deleteCustomModel", args: [{ providerAlias: "p1", id: "m2" }] },
  { call: "deleteCustomModel", args: [{ providerAlias: "p1", id: "m3", type: "embed" }] },
  { call: "getCustomModels" },
  { call: "getMitmAlias" },
  { call: "setMitmAliasAll", args: ["tool1", { a: "b" }] },
  { call: "setMitmAliasAll", args: ["tool2", null] },
  { call: "getMitmAlias", args: ["tool1"] },
  { call: "getMitmAlias", args: ["zzz"] },
  { call: "getMitmAlias", args: [""] },

  { call: "getDisabledModels" },
  { call: "getDisabledByProvider", args: ["p1"] },
  { call: "disableModels", args: ["p1", ["m1", "m2", "m1"]] },
  { call: "disableModels", args: ["p1", "notalist"] },
  { call: "disableModels", args: ["", ["m1"]] },
  { call: "disableModels", args: ["p2", ["z"]] },
  { call: "getDisabledModels" },
  { call: "enableModels", args: ["p1", ["m1"]] },
  { call: "enableModels", args: ["p1", []] },
  { call: "enableModels", args: ["p2", ["z"]] },
  { call: "enableModels", args: ["", ["x"]] },
  { call: "getDisabledModels" },

  { call: "getPricing", as: "pr0" },
  { call: "updatePricing", args: [{ fakeprov: { "fake-model": { prompt_tokens: 7 }, extra: { prompt_tokens: 3 } }, newprov: { m: { prompt_tokens: 1 } } }] },
  { call: "getPricingForModel", args: ["fakeprov", "fake-model"] },
  { call: "getPricingForModel", args: ["fakeprov", "other"] },
  { call: "getPricingForModel", args: ["catprov", "cat-model"] },
  { call: "getPricingForModel", args: ["p", "free-model"] },
  { call: "getPricingForModel", args: ["p", "unknown-model"] },
  { call: "getPricingForModel", args: ["p", ""] },
  { call: "getPricingForModel", args: [null, "free-model"] },
  { call: "getPricing" },
  { call: "advance", args: [6000] },
  { call: "getPricing", as: "pr1" },
  { call: "resetPricing", args: ["fakeprov", "extra"] },
  { call: "resetPricing", args: ["newprov"] },
  { call: "resetPricing", args: [null] },
  { call: "resetPricing", args: ["fakeprov", "zzz"] },
  { call: "resetAllPricing" },
  { call: "getPricing" },

  { call: "exportDb", as: "exp" },
  { call: "importDb", args: [null] },
  { call: "importDb", args: [[]] },
  { call: "importDb", args: [{ apiKeys: [{ id: "x", key: "k", access: { restricted: "yes" } }] }] },
  { call: "importDb", args: [{ settings: { a: 1 }, providerConnections: [{ id: "ic1", provider: "ip", authType: "apikey", name: "N", extra: 1 }, { id: "ic2", provider: "ip", isActive: false }], providerNodes: [{ id: "in1", type: "t" }], proxyPools: [{ id: "ipp", name: "pp" }], apiKeys: [{ id: "iak", key: "ikey", name: "K", access: { restricted: true, allow: ["M"] } }, { id: "iak2", key: "ikey2" }], combos: [{ id: "icb", name: "CB", models: ["m"] }], modelAliases: { x: "y" }, customModels: [{ providerAlias: "p", id: "m" }], mitmAlias: { t: { a: 1 } }, pricing: { pp: { m: { prompt_tokens: 1 } } } }], as: "imp" },
  { call: "importDb", args: [{ apiKeys: [{ id: "x", key: "k", access: { restricted: true, extra: 1 } }] }] },
  { call: "getApiKeys" },
  { call: "getProviderConnections" },
  { call: "getPricing" },
  { call: "dump" },
];

// ---------------------------------------------------------------- scenarios
const w = (root, rel, data) => {
  const f = path.join(root, rel);
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(f, typeof data === "string" ? data : JSON.stringify(data));
};

const LEGACY_MAIN = {
  settings: { cloudEnabled: true, oldKey: 1 },
  providerConnections: [
    { id: "lc1", provider: "lp", authType: "oauth", name: "L1", email: "l@x.io", priority: 2, isActive: false, createdAt: "2025-01-01T00:00:00.000Z", updatedAt: "2025-01-02T00:00:00.000Z", accessToken: "fake-token", providerSpecificData: { username: "lu" } },
    { id: "lc2", provider: "lp", priority: 0 },
    { provider: "lp", name: "no-id" },
  ],
  providerNodes: [{ id: "ln1", type: "custom", name: "LN", baseUrl: "http://lh" }, { id: "ln2" }],
  proxyPools: [{ id: "lpp", name: "LPP", proxyUrl: "http://lproxy", isActive: false }, { id: "lpp2" }],
  apiKeys: [{ id: "lak", key: "legacy-key-0000000000000000", name: "LK", machineId: "lm", createdAt: "2025-01-01T00:00:00.000Z" }],
  combos: [{ id: "lcb", name: "LCB", kind: "fallback", models: ["a", "b"] }],
  modelAliases: { lal: "prov/model", lal2: { provider: "p", model: "m" } },
  customModels: [{ providerAlias: "lp", id: "lm", type: "llm", name: "LM" }],
  mitmAlias: { ltool: { a: "b" } },
  pricing: { lprov: { m: { prompt_tokens: 1 } } },
};
const LEGACY_USAGE = {
  history: [
    { timestamp: "2025-01-01T00:00:00.000Z", provider: "lp", model: "lm", connectionId: "lc1", apiKey: "legacy-key-0000000000000000", endpoint: "/v1/x", cost: 0.5, status: "ok", tokens: { prompt_tokens: 10, completion_tokens: 20 } },
    { provider: "lp", tokens: { input_tokens: 3, output_tokens: 4 } },
  ],
  dailySummary: { "2025-01-01": { requests: 1, promptTokens: 10 }, "2025-01-02": { requests: 2 } },
  totalRequestsLifetime: 7,
};
const LEGACY_DISABLED = { lp: ["m1", "m2"], other: [] };
const LEGACY_DETAILS = { records: [{ id: "rd1", timestamp: "2025-01-01T00:00:00.000Z", provider: "lp", model: "lm", status: 200, request: { headers: { authorization: "Bearer fake" } } }, { id: "rd2", provider: "lp" }] };

// A database as an earlier 9router left it: schemaVersion 1, apiKeys without the access columns.
function seedOldSchema(file) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const db = new DatabaseSync(file);
  db.exec("CREATE TABLE _meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)");
  db.exec("CREATE TABLE apiKeys (id TEXT PRIMARY KEY, key TEXT UNIQUE NOT NULL, name TEXT, machineId TEXT, isActive INTEGER DEFAULT 1, createdAt TEXT NOT NULL)");
  db.exec("CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK (id = 1), data TEXT NOT NULL)");
  db.prepare("INSERT INTO _meta(key, value) VALUES('schemaVersion', '1')").run();
  db.prepare("INSERT INTO _meta(key, value) VALUES('backupSchemaVersion', '1')").run();
  db.prepare("INSERT INTO _meta(key, value) VALUES('appVersion', '0.5.100')").run();
  db.prepare("INSERT INTO apiKeys(id, key, name, isActive, createdAt) VALUES('old1', 'old-key-00000000000000000000', 'Old', 1, '2025-01-01T00:00:00.000Z')").run();
  db.prepare("INSERT INTO settings(id, data) VALUES(1, ?)").run(JSON.stringify({ cloudEnabled: false }));
  db.exec("PRAGMA wal_checkpoint(TRUNCATE)");
  db.close();
}

const SCENARIOS = [
  { name: "migration-fresh", ops: MIGRATION_OPS },
  {
    name: "legacy-json",
    ops: MIGRATION_OPS,
    setup: (dir) => {
      w(dir, "db.json", LEGACY_MAIN);
      w(dir, "usage.json", LEGACY_USAGE);
      w(dir, "disabledModels.json", LEGACY_DISABLED);
      w(dir, "request-details.json", LEGACY_DETAILS);
    },
  },
  {
    name: "legacy-abort",
    ops: MIGRATION_OPS,
    setup: (dir) => {
      w(dir, "db.json", { providerConnections: [{ id: "dup", provider: "p" }, { id: "dup", provider: "p" }], combos: [{ id: "c", name: "C", models: [] }] });
    },
  },
  {
    name: "legacy-invalid-and-marker",
    ops: MIGRATION_OPS,
    setup: (dir) => {
      w(dir, "db.json", "{not json");
      w(dir, "usage.json", LEGACY_USAGE);
      w(dir, ".migrated-from-json", "2025-01-01T00:00:00.000Z");
    },
  },
  {
    name: "old-schema",
    ops: MIGRATION_OPS,
    setup: (dir) => seedOldSchema(path.join(dir, "db", "data.sqlite")),
  },
  { name: "old-schema-crud", ops: CRUD_OPS, setup: (dir) => seedOldSchema(path.join(dir, "db", "data.sqlite")) },
  { name: "crud", ops: CRUD_OPS },
  { name: "crud-then-reboot", ops: [...CRUD_OPS, { call: "advance", args: [6000] }] },
];
// One scenario file per ported repository (rust/testkit/a3-scenarios/), plus `crud-all`.
SCENARIOS.push(...(await loadScenarioFiles({ w, seedOldSchema })));

// ---------------------------------------------------------------- running
const node = process.execPath;
const dataDirOf = (root) => path.join(root, "home", ".9router");

function baseEnv(root) {
  // A clean environment: nothing of this shell's DATA_DIR / salts / feature flags leaks in.
  return {
    PATH: process.env.PATH,
    HOME: path.join(root, "home"),
    TMPDIR: root,
    TZ: "UTC",
    DATA_DIR: dataDirOf(root),
    HEADROOM_URL: "http://fake-headroom:8787",
    CLOUD_URL: "https://fake.cloud.example",
    A3_FAKE_NOW: "1796915000000",
    // "1" = both probes print every clock read with its call site to stderr.
    A3_DEBUG_CLOCK: process.env.A3_DEBUG_CLOCK || "0",
  };
}

function runNode(root, ops) {
  const config = { ops, trace: path.join(root, "trace.jsonl"), results: path.join(root, "results.jsonl") };
  return spawnSync(node, [
    "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
    "--import", path.join(testkit, "a3-loader-register.mjs"),
    path.join(testkit, "a3-node-probe.mjs"), JSON.stringify(config),
  ], { cwd: repo, env: baseEnv(root), encoding: "utf8", timeout: 120_000 });
}

function runRust(root, ops) {
  const config = { ops, trace: path.join(root, "trace.jsonl"), results: path.join(root, "results.jsonl") };
  if (production) config.runtime = "production";
  const cfgFile = path.join(root, "probe-config.json");
  fs.writeFileSync(cfgFile, JSON.stringify(config));
  return spawnSync(probeBin, [cfgFile], {
    cwd: repo, env: baseEnv(root), encoding: "utf8", timeout: 120_000,
  });
}

function runSide(scn, root, side, ops) {
  fs.mkdirSync(path.join(root, "home", ".9router"), { recursive: true });
  try {
    scn.setup?.(dataDirOf(root));
  } catch (e) {
    throw new Error(`${side} setup in ${scn.name}: ${e.message}`);
  }
  const r = side === "rust" ? runRust(root, ops) : runNode(root, ops);
  if (r.status !== 0) throw new Error(`${side} probe exited ${r.status} in ${scn.name}: ${String(r.stderr).slice(0, 400)}`);
  if (side === "rust" && production && !String(r.stderr).includes("A3_PROBE runtime=production")) {
    throw new Error(`Rust probe did not install production runtime in ${scn.name}`);
  }
  const read = (f) => (fs.existsSync(path.join(root, f)) ? fs.readFileSync(path.join(root, f), "utf8") : "");
  return { trace: read("trace.jsonl"), results: read("results.jsonl"), root };
}

function dumpOf(root) {
  const file = path.join(dataDirOf(root), "db", "data.sqlite");
  if (!fs.existsSync(file)) return "";
  const r = spawnSync(node, ["--no-warnings", path.join(testkit, "a3-dump.mjs"), file], { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`dump failed: ${r.stderr}`);
  return r.stdout;
}

// Backup folders: name → dump of its data.sqlite ("" when it has none), sorted by name.
function backupsOf(root) {
  const dir = path.join(dataDirOf(root), "db", "backups");
  if (!fs.existsSync(dir)) return "";
  const names = fs.readdirSync(dir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort();
  let out = "";
  for (const n of names) {
    const f = path.join(dir, n);
    let dump = "";
    if (fs.existsSync(path.join(f, "data.sqlite"))) {
      const r = spawnSync(node, ["--no-warnings", path.join(testkit, "a3-dump.mjs"), path.join(f, "data.sqlite")], { encoding: "utf8" });
      dump = r.status === 0 ? r.stdout : `<dump failed ${r.status}>`;
    }
    const files = fs.readdirSync(f).sort().join(",");
    out += `== ${n} [${files}]\n${dump}`;
  }
  return out;
}

// ---------------------------------------------------------------- normalisation + comparison

/** Both sides as comparable text: trace, results, dump, backups — in that order, with one UUID
 * numbering across all four. Returns one string per side. */
function normalisePair(a, b) {
  // Each side gets its own UUID numbering: the N-th distinct UUID of a run is the same logical
  // value on both sides (same op list, same call order).
  const makeNorm = makeNormaliser;
  const normA = makeNorm(), normB = makeNorm();
  const partsOf = (x) => [x.trace, x.results, dumpOf(x.root), backupsOf(x.root)];
  const render = (parts, root, norm) =>
    ["# trace", "# results", "# dump", "# backups"]
      .map((h, i) => `${h}\n${String(norm(parts[i], root)).trimEnd()}\n`)
      .join("");
  return [render(partsOf(a), a.root, normA), render(partsOf(b), b.root, normB)];
}

function firstDiffs(x, y, max = 3) {
  const [xl, yl] = [x.split("\n"), y.split("\n")];
  const sectionAt = (lines, n) => {
    let cur = "?";
    for (let i = 0; i < n; i++) if (lines[i].startsWith("# ")) cur = lines[i].slice(2);
    return cur;
  };
  const out = [];
  for (let i = 0; i < Math.max(xl.length, yl.length) && out.length < max; i++) {
    if (xl[i] !== yl[i]) {
      const cut = (s) => (s === undefined ? "<end of section>" : s.length > 420 ? s.slice(0, 420) + "…" : s);
      out.push(`[${sectionAt(xl, i)}] line ${i + 1}\n    node: ${cut(xl[i])}\n    rust: ${cut(yl[i])}`);
    }
  }
  if (xl.length !== yl.length) out.push(`line counts differ: node ${xl.length}, rust ${yl.length}`);
  return out;
}

// ---------------------------------------------------------------- main
if (listOnly) {
  for (const s of SCENARIOS) console.log(s.name, s.ops.length, "ops");
  process.exit(0);
}
// NR_DB_PROBE: the Rust probe binary (default: the crate's own debug build). Set it together
// with CARGO_TARGET_DIR when several builds of the crate share the tree.
const probeBin = process.env.NR_DB_PROBE || path.join(repo, "rust/nr-db/target/debug/examples/probe");
if (!selftest && !process.env.NR_DB_PROBE) {
  const b = spawnSync("cargo", ["build", "--quiet", "--example", "probe"], { cwd: path.join(repo, "rust/nr-db"), encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(2); }
}
fs.mkdirSync(scratch, { recursive: true });
const runRoot = path.join(scratch, `${Date.now()}-${process.pid}${selftest ? "-self" : ""}`);
// An operation neither probe knows must not pass because both sides report the same error: a
// scenario that calls a function which is not ported (or not wired into a probe) is a failure.
function notPorted(results) {
  const names = [];
  for (const line of results.split("\n")) {
    if (!line.trim()) continue;
    const message = JSON.parse(line).out?.e?.message ?? "";
    const m = /^NOT_PORTED (\S+)/.exec(message);
    if (m) names.push(m[1]);
  }
  return names;
}

const rows = [];
try {
  const selected = SCENARIOS.filter((s) => !only || s.name === only);
  if (selected.length === 0) {
    console.error(`unknown scenario "${only}" (use --list)`);
    process.exit(2);
  }
  for (const scn of selected) {
    const ops = scn.ops;
    const rootA = path.join(runRoot, scn.name, "node");
    let a, b, ok = true, note = "";
    try {
      a = runSide(scn, rootA, "node", ops);
      if (selftest) {
        // The "Rust" side is the original run a second time, in its own sandbox: the harness
        // must agree with itself (paths and UUIDs differ run to run).
        const rootB = path.join(runRoot, scn.name, "rust");
        b = runSide(scn, rootB, "node", ops);
        const [x, y] = normalisePair(a, b);
        ok = x === y;
        if (!ok) note = firstDiffs(x, y).join("\n");
        const selfMissing = [...notPorted(a.results), ...notPorted(b.results)];
        if (selfMissing.length) {
          ok = false;
          note = `NOT_PORTED ${[...new Set(selfMissing)].join(", ")}`;
        }
        rows.push({ scenario: scn.name, status: ok ? "PASS" : "FAIL", note });
        continue;
      }
      const rootB = path.join(runRoot, scn.name, "rust");
      b = runSide(scn, rootB, "rust", ops);
      const [x, y] = normalisePair(a, b);
      ok = x === y;
      if (!ok) note = firstDiffs(x, y).join("\n");
      const missing = [...notPorted(a.results), ...notPorted(b.results)];
      if (missing.length) {
        ok = false;
        note = `NOT_PORTED ${[...new Set(missing)].join(", ")}`;
      }
    } catch (e) {
      ok = false;
      note = `ERROR ${e.message}`;
    }
    rows.push({ scenario: scn.name, status: ok ? "PASS" : "FAIL", note });
  }
} finally {
  if (!keep) {
    fs.rmSync(runRoot, { recursive: true, force: true });
  } else console.error(`kept ${runRoot}`);
}

let failed = rows.some((r) => r.status !== "PASS");
if (selftest) {
  // A corrupted copy must be reported as a difference.
  const scn = SCENARIOS[0];
  const root = path.join(runRoot, "corrupt", "node");
  const a = runSide(scn, root, "node", scn.ops);
  const b = { ...a, root };
  b.trace = b.trace.replace('"m":"exec"', '"m":"exec-corrupted"');
  const [x, y] = normalisePair(a, b);
  const detected = x !== y;
  rows.push({ scenario: "selftest: corrupted copy", status: detected ? "PASS" : "FAIL", note: detected ? "" : "corruption NOT detected" });
  failed = failed || !detected;
}

const cols = ["status", "note"];
const lines = [`# A3 differential report (${selftest ? "self-test: original vs original" : "original vs Rust"})`, "", `| scenario | ${cols.join(" | ")} |`, `|---|---|---|`];
for (const r of rows) lines.push(`| ${r.scenario} | ${r.status} | ${String(r.note).replaceAll("|", "\\|").replaceAll("\n", "<br>")} |`);
lines.push("", `${rows.length} scenarios, ${rows.filter((r) => r.status === "PASS").length} PASS, ${rows.filter((r) => r.status !== "PASS").length} FAIL`);
const report = lines.join("\n") + "\n";
process.stdout.write(report);
if (!selftest && !only) fs.writeFileSync(path.join(testkit, "a3-diff-report.md"), report);
process.exit(failed ? 1 : 0);
