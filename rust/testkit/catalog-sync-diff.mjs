// The model catalog: what a sync writes and what every capability lookup then answers, the original
// against both Rust ports; then /v1/models, the sync status and an image chat on the real server.
// The upstream catalog is a file. Nothing here contacts models.dev or a provider.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs catalog-sync-diff.mjs [--upstream api.json] [--selftest]
// Without --upstream a small catalog of edge cases is used; with it, that one as well.
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "catalog-sync-"));
const realHome = process.env.HOME;
const selftest = process.argv.includes("--selftest");
const given = process.argv.includes("--upstream") ? process.argv[process.argv.indexOf("--upstream") + 1] : null;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: password };
const [nodeDir, rustDir] = ["node", "rust"].map((name) => {
  const dir = path.join(scratch, name);
  mkdirSync(path.join(dir, "db"), { recursive: true });
  writeFileSync(path.join(dir, "machine-id"), "catalog-sync-machine", { mode: 0o600 });
  return dir;
});
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir });
const print = (text) => process.stdout.write(`${text}\n`);
for (const name of ["log", "warn", "error"]) console[name] = () => {};
const realFetch = globalThis.fetch;
const load = (file) => import(pathToFileURL(path.join(root, file)).href);

let passed = 0;
let failed = 0;
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  if (failed > 25) return;
  let at = 0;
  while (at < node.length && node[at] === rust[at]) at += 1;
  const cut = (text) => text.slice(Math.max(0, at - 90), at + 150);
  print(`RED ${name}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}
const same = (name, node, rust) => check(name, JSON.stringify(node), JSON.stringify(rust));

// ---- edge cases of the rules in sync.js
const model = (context, output, input, cost, more) => ({ limit: { context, output }, modalities: { input }, cost, ...more });
const price = { input: 1.1, output: 2.7 };
const edges = {
  anthropic: { models: { "claude-opus-4-6": model(777, 888, ["text", "image", "pdf"], { ...price, cache_read: 0.1, cache_write: 1.25, reasoning: 3, tiers: [{ tier: { type: "other", size: 1 }, ...price }, { tier: { type: "context", size: 200000 }, input: 2, output: 4, cache_read: 0.3 }] }, { reasoning: true }) } },
  zhipuai: { models: { "GLM-5.2": model(1234, 0, ["text", "video"], price), "org/glm-5.2:free": model(4321, 99, ["audio"], { input: 0, output: 0 }) } },
  minimax: { models: { "MiniMax-Future-9": model(9000, 900, ["text"], { input: "1", output: 2 }), "MiniMax-M2.5": model(5, 6, ["image"], price) } },
  mygate: { models: { "Org/Cool-1": model(64000, 4000, ["text", "image"], price), nolimit: {}, half: model(-1, 10, [], null), "Org/Cool-1:free": model(1, 2, ["pdf"], price) } },
  own: { models: { listed: model(50000, 5000, ["text", "image"], price) } },
  empty: {}, github: { models: { "gpt-5": model(3000, 300, ["image"], price) } },
  "github-copilot": { models: { "gpt-5": model(2000, 200, ["text", "image", "audio"], { ...price, reasoning: null }) } },
};

let server;
let upstreamServer;
try {
  const lib = await load("src/lib/db/index.js");
  const { getAdapter } = await load("src/lib/db/driver.js");
  const { getCapabilitiesForModel } = await load("open-sse/providers/capabilities.js");
  const { default: registry } = await load("open-sse/providers/registry/index.js");
  const sync = await load("src/lib/modelCatalog/sync.js");
  const override = await load("open-sse/providers/customCapsOverride.js");

  // ---- one custom gateway on this machine that lists its models itself
  const seen = [];
  upstreamServer = http.createServer((request, answer) => {
    let body = "";
    request.on("data", (part) => { body += part; }).on("end", () => {
      seen.push(body);
      answer.writeHead(200, { "content-type": "application/json" });
      answer.end(JSON.stringify({ id: "x", object: "chat.completion", created: 1, model: "m", choices: [{ index: 0, message: { role: "assistant", content: "fine" }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } }));
    });
  }).listen(0, "127.0.0.1");
  await new Promise((ready) => upstreamServer.once("listening", ready));
  const own = "openai-compatible-chat-own";
  const data = { prefix: "own", apiType: "chat", baseUrl: `http://127.0.0.1:${upstreamServer.address().port}/v1`, nodeName: "Own" };
  await lib.createProviderNode({ id: own, type: "openai-compatible", name: "Own", ...data });
  await lib.createProviderConnection({ provider: own, authType: "apikey", name: "own", apiKey: "fake-secret", isActive: true, testStatus: "active", providerSpecificData: { ...data, enabledModels: ["listed", "plain", "ticked", "unticked"] } });
  for (const [id, caps] of [["ticked", { vision: true, tools: false, nonsense: true, contextWindow: true }], ["unticked", { vision: false }]]) await lib.addCustomModel({ providerAlias: own, id, caps });
  await lib.addCustomModel({ providerAlias: "openai", id: "gpt-5", caps: { pdf: true } });
  await override.installCustomCapsSource();
  const [customModels, nodes] = [await lib.getCustomModels(), await lib.getProviderNodes()];

  const sources = [["edges", edges]];
  if (given) sources.unshift(["given", JSON.parse(readFileSync(given, "utf8"))]);
  for (const [name, catalog] of sources) {
    // ---- the files of a sync
    const upstreamFile = path.join(scratch, `${name}.json`);
    writeFileSync(upstreamFile, JSON.stringify(catalog));
    globalThis.fetch = async (url) => {
      if (String(url) !== "https://models.dev/api.json") throw new Error(`unexpected request ${url}`);
      return new Response(readFileSync(upstreamFile), { status: 200 });
    };
    const result = await sync.syncModelCatalog();
    globalThis.fetch = () => Promise.reject(new Error("offline"));
    if (!result) throw new Error(`the original could not sync: ${sync.getSyncState().lastError}`);
    const file = path.join(nodeDir, "model-catalog.json");
    const written = JSON.parse(readFileSync(file, "utf8"));

    // ---- every registered model, every upstream model, the custom ones, and odd input
    const cases = [];
    for (const provider of registry) for (const { id } of provider.models || []) cases.push([provider.id, id, null], [provider.id, id, "own"]);
    for (const [provider, { models }] of Object.entries(catalog)) for (const id of Object.keys(models || {})) cases.push([provider, id, null], [own, id, provider]);
    for (const provider of [own, "own", "openai", null, ""]) for (const id of ["listed", "Listed:free", "x/listed", "ticked", "unticked", "plain", "gpt-5", "claude-opus-4-6", "", null]) cases.push([provider, id, null], [provider, id, "own"], [provider, id, ""]);
    const [spec, out] = [path.join(scratch, `${name}-spec.json`), path.join(scratch, `${name}-out.json`)];
    writeFileSync(spec, JSON.stringify({ upstream: upstreamFile, file, customModels, nodes, cases }));
    const run = spawnSync("cargo", ["run", "--quiet", "--manifest-path", path.join(root, "rust/nr-xlate-shared/Cargo.toml"), "--example", "catalog_sync_probe", "--", spec, out], { encoding: "utf8", env: { ...process.env, HOME: realHome } });
    if (run.status !== 0) throw new Error(`the Rust probe failed: ${run.stderr.slice(-1500)}`);
    const rust = JSON.parse(readFileSync(out, "utf8"));
    for (const half of ["models", "providers", "prices"]) same(`${name}: ${half}`, written[half], rust.built[half]);
    same(`${name}: the trimmed copy`, JSON.parse(readFileSync(path.join(nodeDir, "model-catalog-raw.json"), "utf8")), rust.slim);
    cases.forEach(([provider, id, source], at) => {
      const node = getCapabilitiesForModel(provider, id, source ?? undefined);
      same(`${name}: ${JSON.stringify(cases[at])}`, node, rust.catalog[at]);
      same(`${name}: port ${JSON.stringify(cases[at])}`, node, rust.port[at]);
    });
    const { models, providers, prices } = written;
    print(`${name}: ${[models, providers, prices].map((half) => Object.keys(half).length).join("/")} entries, ${cases.length} lookups`);
  }

  // ---- the real server on a copy of the database and of the file (the edge cases)
  const db = await getAdapter();
  db.exec(`VACUUM INTO '${path.join(rustDir, "db/data.sqlite").replaceAll("'", "''")}'`);
  copyFileSync(path.join(nodeDir, "model-catalog.json"), path.join(rustDir, "model-catalog.json"));
  const probe = http.createServer().listen(0, "127.0.0.1");
  await new Promise((ready) => probe.once("listening", ready));
  const { port } = probe.address();
  await new Promise((done) => probe.close(done));
  const base = `http://127.0.0.1:${port}`;
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", DATA_DIR: rustDir, HOST: "127.0.0.1", PORT: String(port) };
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  const up = () => realFetch(`${base}/api/health`).then((answer) => answer.ok, () => false);
  for (let i = 0; i < 80 && !(await up()); i += 1) await new Promise((done) => setTimeout(done, 250));
  const json = { "content-type": "application/json" };
  const login = await realFetch(`${base}/api/auth/login`, { method: "POST", headers: json, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login ${login.status}`);
  const cookie = login.headers.get("set-cookie").split(";")[0];

  const { GET: status } = await load("src/app/api/models/catalog-sync/route.js");
  // This run of the original has synced; the server has not.
  const quiet = (text, dir) => ({ ...JSON.parse(text.replaceAll(dir, "DATA")), lastSync: null, lastResult: null, fileVersion: null });
  same("sync status", quiet(await (await status()).text(), nodeDir), quiet(await (await realFetch(`${base}/api/models/catalog-sync`, { headers: { cookie } })).text(), rustDir));

  const { GET: list } = await load("src/app/api/v1/models/route.js");
  const created = await (await realFetch(`${base}/api/keys`, { method: "POST", headers: { ...json, cookie }, body: JSON.stringify({ name: "test" }) })).json();
  const auth = { authorization: `Bearer ${created.key}` };
  const rows = (text) => Object.fromEntries(JSON.parse(text).data.filter((row) => row.owned_by === "own").map((row) => [row.id, row]));
  const node = rows(await (await list(new Request("http://localhost/api/v1/models"))).text());
  const rust = rows(await (await realFetch(`${base}/v1/models`, { headers: auth })).text());
  same("/v1/models of the custom gateway", node, rust);
  same("/v1/models: the synced limits", [50000, true], [rust["own/listed"]?.context_length, rust["own/listed"]?.capabilities.vision]);
  same("/v1/models: the ticked box", [true, false], [rust["own/ticked"]?.capabilities.vision, rust["own/unticked"]?.capabilities.vision]);

  // ---- an image reaches the gateway when chatCore.js:187 says the model sees it. A chat asks with
  // the node's id, not its prefix, so the catalog's entry for "own" does not count there.
  const image = { type: "image_url", image_url: { url: "data:image/png;base64,iVBORw0KGgo=" } };
  same("the ticked box decides", [true, false], ["ticked", "unticked"].map((id) => getCapabilitiesForModel(own, id).vision));
  for (const id of ["ticked", "listed", "unticked"]) {
    const kept = getCapabilitiesForModel(own, id).vision;
    seen.length = 0;
    const body = JSON.stringify({ model: `own/${id}`, stream: false, messages: [{ role: "user", content: [{ type: "text", text: "see" }, image] }] });
    const answer = await realFetch(`${base}/v1/chat/completions`, { method: "POST", headers: { ...json, ...auth }, body });
    same(`the image of a chat with own/${id}`, [200, kept], [answer.status, seen.at(-1)?.includes("image_url") ?? null]);
  }
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  server?.kill("SIGTERM");
  upstreamServer?.close();
}
print(`CATALOG SYNC ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
