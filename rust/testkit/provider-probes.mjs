// Records what the original asks each provider when an account or key is tested and when its models
// are listed, and how it judges every status: rust/app/src/units/provider_probes.json.
// `undici`, the only way out of the original, is replaced before anything loads, and a socket to
// another machine is refused, so no provider is contacted.
// Usage (from rust/testkit): node --no-warnings --import ./b1-loader-register.mjs provider-probes.mjs [--check]
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const stub = `export const fetch = (...args) => globalThis.recordFetch(...args);
export class Agent {} export class ProxyAgent {} export class Dispatcher {}
export const setGlobalDispatcher = () => {}; export const getGlobalDispatcher = () => new Agent();
export default { fetch, Agent, ProxyAgent };`;
registerHooks({
  resolve: (name, context, next) => (name === "undici" ? { url: `data:text/javascript,${encodeURIComponent(stub)}`, shortCircuit: true } : next(name, context)),
});
net.Socket.prototype.connect = () => { throw new Error("a socket was opened"); };
Object.assign(process.env, { DATA_DIR: mkdtempSync(path.join(os.tmpdir(), "provider-probes-")), JWT_SECRET: "x", API_KEY_SECRET: "x", MACHINE_ID_SALT: "x" });

const KEY = "KEYPLACEHOLDER";
let status = 200;
/** The status of the first request when it differs from the later ones. */
let opening = null;
let text = "{}";
let asked = [];
globalThis.recordFetch = async (url, options = {}) => {
  const all = options.headers instanceof Headers ? [...options.headers] : Object.entries(options.headers ?? {});
  const headers = all.filter(([name, value], at) => !all.slice(0, at).some(([n, v]) => n.toLowerCase() === name.toLowerCase() && v === value));
  const now = opening && !asked.length ? opening : status;
  asked.push({ method: options.method ?? "GET", url: String(url), headers, ...(options.body ? { body: String(options.body) } : {}) });
  return new Response(text, { status: now });
};
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
for (const name of ["log", "warn", "error", "info"]) console[name] = () => {};
const { testSingleConnection } = await load("src/app/api/providers/[id]/test/testUtils.js");
const validate = await load("src/app/api/providers/validate/route.js");
const models = await load("src/app/api/providers/[id]/models/route.js");
const lib = await load("src/lib/db/index.js");

const gate = readFileSync(path.join(root, "rust/app/src/units/nr_chat_gate.rs"), "utf8");
const list = gate.slice(gate.indexOf("const REGISTRY_PROVIDERS")).split("];")[0];
const providers = [...list.matchAll(/"([a-z0-9-]+)"/g)].map(([, id]) => id);
const STATUSES = [200, 400, 401, 402, 403, 404, 405, 418, 422, 429, 500, 502, 503, 529];
const skipped = [];

/** A first request that is asked again in another way when its answer proves nothing. */
async function recordPair(name, run) {
  opening = 400;
  const second = await record(name, run, 2);
  opening = null;
  if (!second) return null;
  const unclear = [];
  const answers = {};
  let first;
  for (status of STATUSES) {
    asked = [];
    const { valid, error } = await run();
    first ??= asked[0];
    if (asked.length === 2) unclear.push(status);
    else answers[status] = valid ? null : error;
  }
  return { ...first, answers, unclear, then: second };
}

/** The last of `requests` requests and its judgement by status, or null when it is not that simple. */
async function record(name, run, requests = 1) {
  let request;
  const answers = {};
  for (status of STATUSES) {
    for (text of ["{}", '{"error":{"message":"m"}}']) {
      asked = [];
      const { valid, error } = await run();
      const shape = JSON.stringify(asked);
      const answer = valid ? null : String(error).replaceAll(String(status), "{status}");
      const same = answers[status] === undefined || answers[status] === answer;
      if (asked.length !== requests || (request && request !== shape) || !same || (valid && error)) {
        if (requests === 1 && asked.length === 2) return recordPair(name, run);
        skipped.push(`${name} (${status}, ${asked.length} requests)`);
        return null;
      }
      request = shape;
      answers[status] = answer;
    }
  }
  return { ...JSON.parse(request).at(-1), answers };
}

const probes = {};
for (const provider of [...providers, "codex"]) {
  const login = provider === "codex";
  const now = new Date().toISOString();
  const row = await lib.createProviderConnection({ provider, name: "t", isActive: true, ...(login
    ? { authType: "oauth", accessToken: KEY, refreshToken: "", expiresAt: "2099-01-01T00:00:00.000Z", lastRefreshAt: now }
    : { authType: "apikey", apiKey: KEY }) });
  const probe = {};
  probe.test = await record(`${provider} test`, () => testSingleConnection(row.id));
  if (!login) {
    probe.validate = await record(`${provider} validate`, async () => {
      const body = JSON.stringify({ provider, apiKey: KEY });
      return (await validate.POST(new Request("http://localhost/", { method: "POST", body }))).json();
    });
  }
  status = 200;
  text = JSON.stringify({ data: [{ id: "m-1", extra: 1 }, { id: "m-2", name: "Two", display_name: "2" }] });
  asked = [];
  const listed = await models.GET(new Request("http://localhost/"), { params: Promise.resolve({ id: row.id }) });
  const answer = await listed.json();
  const ids = answer.models?.map((model) => model.id).filter((id) => !id.endsWith("-review")).join();
  const [one, two] = answer.models ?? [];
  const untouched = one?.extra === 1 && (login || one.name === undefined) && two?.display_name === "2";
  if (asked.length === 1 && ids === "m-1,m-2" && untouched) [probe.models] = asked;
  else if (listed.status === 400) probe.models = "none";
  else skipped.push(`${provider} models (${listed.status}, ${asked.length} requests, ${ids})`);
  probes[provider] = Object.fromEntries(Object.entries(probe).filter(([, value]) => value));
}

const file = path.join(root, "rust/app/src/units/provider_probes.json");
const output = `${JSON.stringify(probes, null, 1)}\n`;
const stale = process.argv.includes("--check") && readFileSync(file, "utf8") !== output;
if (!process.argv.includes("--check")) writeFileSync(file, output);
const count = (kind) => Object.values(probes).filter((probe) => probe[kind]).length;
process.stdout.write(`PROBES ${stale ? "STALE" : "OK"}: ${Object.keys(probes).length} providers, test ${count("test")}, validate ${count("validate")}, models ${count("models")}\n`);
process.stdout.write(`not simple: ${skipped.join("; ")}\n`);
process.exit(stale ? 1 : 0);
