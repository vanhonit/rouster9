// Setup of Claude Code, Codex and Hermes: the original routes against the standalone Rust server.
// Each side has its own made-up home folder, and after every request the files in both are compared.
// The real home folder is never used.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs cli-tools-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "cli-tools-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20452;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: password };
const [nodeHome, rustHome, bin] = ["node", "rust", "bin"].map((name) => path.join(scratch, name));
for (const folder of [nodeHome, rustHome, bin]) fs.mkdirSync(folder);
const PATH = `${bin}:/usr/bin:/bin`;
Object.assign(process.env, shared, { HOME: nodeHome, DATA_DIR: path.join(nodeHome, "data"), PATH });
if (os.homedir() !== nodeHome) throw new Error("the home folder was not replaced");
const realFetch = globalThis.fetch;
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
const print = (text) => process.stdout.write(`${text}\n`);
for (const name of ["log", "warn", "error"]) console[name] = () => {};
const routes = {};
for (const name of ["claude-settings", "codex-settings", "codex-profiles", "hermes-settings", "hermes-profiles"]) {
  routes[name] = await load(`src/app/api/cli-tools/${name}/route.js`);
}
const { parseTOML } = await import(pathToFileURL(path.join(root, "node_modules/confbox/dist/index.mjs")).href);

let passed = 0;
let failed = 0;
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  let at = 0;
  while (node[at] === rust[at]) at += 1;
  const cut = (text) => JSON.stringify(text.slice(Math.max(0, at - 90), at + 170));
  print(`RED ${name}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}

const put = (file, text) => {
  for (const home of [nodeHome, rustHome]) {
    const target = path.join(home, file);
    if (text === null) { fs.rmSync(target, { recursive: true, force: true }); continue; }
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, text);
  }
};
const sorted = (value) => (value && typeof value === "object" && !Array.isArray(value)
  ? Object.fromEntries(Object.keys(value).sort().map((key) => [key, sorted(value[key])]).filter(([, one]) => JSON.stringify(one) !== "{}"))
  : value);
/** Every config file of a home. Codex' config by meaning, as Rust keeps its comments. */
const files = (home) => {
  const found = [];
  for (const top of [".claude", ".claude.json", ".codex", ".hermes"]) {
    const start = path.join(home, top);
    if (!fs.existsSync(start)) continue;
    const all = fs.statSync(start).isDirectory() ? fs.readdirSync(start, { recursive: true }).map((name) => path.join(start, name)) : [start];
    for (const file of all.sort()) {
      if (!fs.statSync(file).isFile()) continue;
      let text = fs.readFileSync(file, "utf8");
      if (file.endsWith("/config.toml")) { try { text = JSON.stringify(sorted(parseTOML(text))); } catch { /* as it is */ } }
      // Rust leaves this file alone when nothing in it changes, the original writes it anyway.
      if (file.endsWith(".claude.json")) text = JSON.stringify(JSON.parse(text));
      if (file.endsWith(".claude.json") && text === "{}") continue;
      found.push(`${path.relative(home, file)}\n${text}`);
    }
  }
  return found.join("\n----\n");
};
const clean = (text) => text.replaceAll(nodeHome, "HOME").replaceAll(rustHome, "HOME");

let server;
try {
  server = spawn(path.join(root, "rust/app/target/debug/rouster9"), [], {
    stdio: "ignore",
    env: { PATH, ...shared, HOME: rustHome, DATA_DIR: path.join(rustHome, "data"), NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", HOST: "127.0.0.1", PORT: String(port) },
  });
  for (let i = 0; i < 80; i += 1) {
    if (await realFetch(`${base}/api/health`).then((answer) => answer.ok, () => false)) break;
    await new Promise((done) => setTimeout(done, 250));
  }
  const login = await realFetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const askRust = async (method, url, body) => {
    const answer = await realFetch(`${base}/api/cli-tools/${url}`, { method, body, headers: { cookie } });
    return `${answer.status} ${await answer.text()}`;
  };
  const both = async (method, url, body) => {
    const text = body === undefined || typeof body === "string" ? body : JSON.stringify(body);
    const request = new Request(`http://localhost/api/cli-tools/${url}`, { method, body: text });
    const answer = await routes[url.split("?")[0]][method](request);
    // ADR-064: this server is Rouster9; its removed-successfully message says so where the
    // original's says 9Router. Rename exactly that one text, nothing else.
    const node = `${answer.status} ${(await answer.text()).replace(
      "9Router settings removed successfully",
      "Rouster9 settings removed successfully",
    )}`;
    const name = `${method} ${url} ${text ?? ""}`.slice(0, 200);
    check(name, clean(node), clean(await askRust(method, url, text)));
    check(`files after ${name}`, clean(files(nodeHome)), clean(files(rustHome)));
  };
  const status = async () => { for (const name of Object.keys(routes)) await both("GET", name); };

  // ---- nothing installed, then programs without a config
  await status();
  for (const name of ["claude-settings", "codex-settings", "hermes-settings"]) await both("DELETE", name);
  for (const name of ["claude", "codex", "hermes"]) fs.writeFileSync(path.join(bin, name), "#!/bin/sh\n", { mode: 0o755 });
  await status();

  // ---- Claude Code
  const env = { ANTHROPIC_BASE_URL: base, ANTHROPIC_AUTH_TOKEN: "fake-token", ANTHROPIC_DEFAULT_OPUS_MODEL: "cx/gpt-6.2-sol[1m]" };
  const claude = (body) => both("POST", "claude-settings", body);
  const seeds = [null, "{}", JSON.stringify({ theme: "dark é", permissions: { allow: ["Bash"], deny: [] }, env: { MINE: "1", ANTHROPIC_AUTH_TOKEN: "older", ANTHROPIC_CUSTOM_HEADERS: "x-a: 1\nx-b: 2", CLAUDE_CODE_GATEWAY_HINT_HEADERS: "0" }, precomputeCompactionEnabled: true, hooks: {} })];
  for (const seed of seeds) {
    put(".claude/settings.json", seed);
    put(".claude.json", seed && JSON.stringify({ projects: { "/a": {} }, mcpServers: { other: { url: "u" } } }));
    await claude({ env });
    await claude({ env: { ...env, ANTHROPIC_BASE_URL: `${base}/v1` }, exaMcpEnabled: true, autoCompactWindow: 200000, compactModel: "cx/gpt-6-luna" });
    await both("GET", "claude-settings");
    await claude({ env, compactModel: " cx/other[1M] " });
    await claude({ env, compactModel: "" });
    await claude({ env, compactModel: "m", exaMcpEnabled: true });
    await both("DELETE", "claude-settings");
    await both("DELETE", "claude-settings");
    await both("GET", "claude-settings");
  }
  for (const body of [{}, { env: [] }, { env: "x" }, { env, compactModel: "a,b" }, { env, compactModel: "[1m]" }, { env, compactModel: "é" }, { env, compactModel: 5 }, "{bad", "null"]) await claude(body);
  put(".claude/settings.json", '{"env": {"ANTHROPIC_BASE_URL": "x",},}');
  await both("GET", "claude-settings");

  // ---- Codex
  const codex = (body) => both("POST", "codex-settings", body);
  const good = { baseUrl: base, apiKey: "fake-key", model: "cx/gpt-6.2-sol" };
  const toml = `# my notes\nmodel = "gpt-6-sol" # mine\napproval_policy = "never"\nnotify = ["a", "b"]\n\n[model_providers.other]\nname = "Other"\nbase_url = "http://x"\n\n[agents.subagent]\nmodel = "old"\n\n[agents.reviewer]\nmodel = "r"\n\n[projects."/a b"]\ntrust_level = "trusted"\n`;
  for (const seed of [null, "", toml, 'model_providers = { other = { name = "o" } }\nagents = { max_threads = 3 }\n']) {
    put(".codex/config.toml", seed);
    await codex(good);
    await codex({ ...good, baseUrl: `${base}/v1`, subagentModel: "cx/gpt-6-luna" });
    await both("DELETE", "codex-settings");
    await both("DELETE", "codex-settings");
  }
  await both("GET", "codex-profiles");
  for (const body of [{}, { baseUrl: base }, "{bad", "null"]) await codex(body);
  const profile = (method, body) => both(method, "codex-profiles", body);
  for (const name of ["b_x", " Fast ", "b-x", "b1", "a", "bx"]) await profile("POST", { name, model: ` cx/${name.trim()} ` });
  for (const body of [{ name: "config", model: "m" }, { name: "../x", model: "m" }, { name: "x" }, { name: "x", model: 'a"b' }, { name: "x", model: "a\nb" }, { name: 5, model: "m" }, { name: "x".repeat(65), model: "m" }, "{bad"]) await profile("POST", body);
  put(".codex/odd.config.toml", "x = 1\n  model = 'single'\n");
  put(".codex/none.config.toml", "");
  await profile("GET");
  for (const body of [{ name: "FAST" }, { name: "fast" }, { name: "../config" }, {}]) await profile("DELETE", body);

  // ---- Hermes
  const hermes = (body, query = "") => both("POST", `hermes-settings${query}`, body);
  const all = [{ role: "default", model: "team" }, { role: "delegation", model: "cx/gpt-6-luna" }, { role: "vision", model: "cx/v" }, { role: "compression", model: "cx/c" }];
  const own = "# top\nmodel:\n  default: \"claude\"\n  provider: anthropic\n\n# between\ntools:\n  - a\n  # inside\ndelegation:\n  max: 3\n  model: 'x'\n  provider: openrouter\nauxiliary:\n  vision:\n    provider: \"auto\"\n    model: \"\"\n  title:\n    provider: custom\n    model: t\n    base_url: http://localhost:1/v1\nstt:\n  enabled: false\n  language: vi\n  local:\n    model: base\n  openai:\n    model: whisper-1\n    timeout: 5\nlast: \"é\"\n";
  const yamls = [null, "", 'model: ""\nother: 1\n', "other: 1", own, own.replaceAll("\n", "\r\n"), "model:\n  default: a\n\n\nauxiliary:\n  vision:\n    model: v"];
  for (const yaml of yamls) {
    put(".hermes/config.yaml", yaml);
    put(".hermes/.env", yaml && "BOT_TOKEN=fake-bot\nOPENAI_API_KEY=old\nLAST=1");
    await both("GET", "hermes-settings");
    await hermes({ baseUrl: base, model: "team" });
    await hermes({ baseUrl: `${base}/v1`, apiKey: "fake-key", selections: all });
    await hermes({ baseUrl: base, audio: { enabled: true, model: "groq/whisper" } });
    await both("GET", "hermes-settings");
    await hermes({ baseUrl: base, model: "x", audio: { enabled: "false" } });
    await hermes({ baseUrl: base, model: "x", audio: { enabled: "1", model: " y " } });
    await both("DELETE", "hermes-settings");
    await both("DELETE", "hermes-settings", {});
  }
  put(".hermes/config.yaml", own);
  await both("DELETE", "hermes-settings", {});
  await both("GET", "hermes-settings");
  put(".hermes/profiles/zeta/config.yaml", 'model:\n  default: "z"\n  provider: "custom"\n  base_url: "https://far/v1"\nauxiliary:\n  vision:\n    provider: custom\n    model: v\ndelegation:\n  provider: custom\n  model: d\n');
  put(".hermes/profiles/Alpha/SOUL.md", "x");
  put(".hermes/profiles/alpha_2/profile.yaml", "display_name: \"Second one\"\n");
  put(".hermes/profiles/bare/logs/x", "x");
  put(".hermes/profiles/-bad/config.yaml", "x");
  put(".hermes/profiles/other/config.yaml", "model:\n  default: o\n  provider: openrouter\n");
  await both("GET", "hermes-profiles");
  await hermes({ baseUrl: base, model: "p", profile: "zeta" });
  await hermes({ baseUrl: base, model: "p" }, "?profile=Alpha");
  await hermes({ baseUrl: base, model: "p", profile: "none" });
  await hermes({ baseUrl: base, model: "p", profile: "../zeta" });
  await hermes({ baseUrl: base, model: "fresh", apiKey: "fake-key", applyToAll: true });
  await hermes({ baseUrl: "http://10.0.0.1:1", audio: { enabled: false } }, "?applyToAll=1");
  await both("GET", "hermes-profiles");
  for (const query of ["?profile=zeta", "?profile=none", "?profile=a/b", "?profile=default"]) await both("GET", `hermes-settings${query}`);
  await both("DELETE", "hermes-settings", { profile: "zeta" });
  await both("DELETE", "hermes-settings?profile=other", "");
  for (const body of [{}, { baseUrl: base }, { model: "x" }, { baseUrl: base, selections: [{ role: "vision", model: "x" }] }, { baseUrl: base, audio: { enabled: true } }, "{bad", "null"]) await hermes(body);

  // ---- on purpose different: the user's own files are never lost
  const rustOnly = async (name, want, method, url, body, file) => {
    const before = fs.readFileSync(path.join(rustHome, file), "utf8");
    const answer = await askRust(method, url, JSON.stringify(body));
    check(name, `${want} unchanged`, `${answer.slice(0, 3)} ${fs.readFileSync(path.join(rustHome, file), "utf8") === before ? "unchanged" : "CHANGED"}`);
  };
  put(".codex/config.toml", 'model = "x"\n[broken\nkeep = 1\n');
  await rustOnly("unreadable Codex config is kept", 409, "POST", "codex-settings", good, ".codex/config.toml");
  await rustOnly("unreadable Codex config survives Reset", 409, "DELETE", "codex-settings", {}, ".codex/config.toml");
  put(".claude/settings.json", '{"a": 1,}');
  await rustOnly("unreadable Claude settings are kept", 409, "POST", "claude-settings", { env }, ".claude/settings.json");
  for (const body of [{ baseUrl: base, model: 'a"\nevil: 1' }, { baseUrl: base, model: "m", apiKey: "k\nEVIL=1" }, { baseUrl: base, selections: [{ role: "default", model: "m" }, { role: "a.*", model: "m" }] }]) {
    await rustOnly(`no line is smuggled in ${JSON.stringify(body)}`, 400, "POST", "hermes-settings", body, ".hermes/config.yaml");
  }
  put(".codex/config.toml", toml);
  put(".codex/auth.json", JSON.stringify({ auth_mode: "chatgpt", OPENAI_API_KEY: "fake-own-key", tokens: { a: 1 } }));
  await rustOnly("the user's own Codex login survives Reset", 200, "DELETE", "codex-settings", {}, ".codex/auth.json");
  const made = await (await realFetch(`${base}/api/keys`, { method: "POST", headers: { cookie, "content-type": "application/json" }, body: JSON.stringify({ name: "t" }) })).json();
  put(".codex/auth.json", JSON.stringify({ auth_mode: "apikey", OPENAI_API_KEY: made.key }));
  await askRust("DELETE", "codex-settings");
  check("a key of this server leaves Codex' login", "false", String(fs.existsSync(path.join(rustHome, ".codex/auth.json"))));
  await askRust("POST", "codex-settings", JSON.stringify(good));
  check("comments in Codex' config survive", "true", String(fs.readFileSync(path.join(rustHome, ".codex/config.toml"), "utf8").includes("# my notes")));

  // ---- permissions, links and leftovers
  const config = path.join(rustHome, ".codex/config.toml");
  fs.chmodSync(config, 0o640);
  fs.renameSync(config, path.join(rustHome, "real.toml"));
  fs.symlinkSync(path.join(rustHome, "real.toml"), config);
  await askRust("POST", "codex-settings", JSON.stringify(good));
  check("a linked file stays a link with its permissions", "true 640", `${fs.lstatSync(config).isSymbolicLink()} ${(fs.statSync(config).mode & 0o777).toString(8)}`);
  fs.rmSync(config);
  await askRust("POST", "codex-settings", JSON.stringify(good));
  check("a new file with a key is private", "600", (fs.statSync(config).mode & 0o777).toString(8));
  const left = fs.readdirSync(rustHome, { recursive: true }).filter((name) => path.basename(name).startsWith(".9router-"));
  check("no draft is left", "", left.join());

  const statuses = JSON.parse((await askRust("GET", "all-statuses")).slice(4));
  check("status of all tools", "19 claude,codex,hermes", `${Object.keys(statuses).length} ${Object.keys(statuses).filter((name) => statuses[name]).join()}`);
  for (const [method, name] of [["GET", "claude-settings"], ["POST", "codex-settings"], ["DELETE", "hermes-settings"], ["GET", "all-statuses"]]) {
    check(`no session ${method} ${name}`, "401", String((await realFetch(`${base}/api/cli-tools/${name}`, { method })).status));
  }
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  server?.kill("SIGKILL");
}
print(`CLI TOOLS ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
