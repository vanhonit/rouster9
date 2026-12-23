// Writes three files of the Rust server from the original's code:
//   nr_quota_cases.json  what services/usage/{codex,glm,deepseek}.js make of many quota answers
//   provider_ui.json     the name of each provider, and whether its API key has a quota page
//   ui_model_groups.json the order of AI_MODELS; a group the Rust catalog lacks (speech) with its models
// Every answer is made up here. The original keeps its own copy of undici, so replacing `fetch` does
// NOT stop its requests: they go to a server on this machine through the relay option, and a socket
// to any other machine is refused.
// Usage (from rust/testkit): node --no-warnings --import ./b1-loader-register.mjs quota-cases.mjs [--check]
import { readFileSync, writeFileSync } from "node:fs";
import { mkdtempSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
process.env.DATA_DIR = mkdtempSync(path.join(os.tmpdir(), "quota-cases-"));
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
let next;
const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function guarded(...args) {
  const options = Array.isArray(args[0]) ? args[0][0] : args[0];
  if (options?.host !== "127.0.0.1") throw new Error(`refused a connection to ${options?.host}`);
  return connect.apply(this, args);
};
let asked = 0;
const server = http.createServer((request, answer) => {
  asked += 1;
  answer.writeHead(next.status, { "content-type": "application/json" }).end(next.text);
}).listen(0, "127.0.0.1");
await new Promise((done) => server.once("listening", done));
const here = { vercelRelayUrl: `http://127.0.0.1:${server.address().port}` };
const { getCodexUsage } = await load("open-sse/services/usage/codex.js");
const { getGlmUsage } = await load("open-sse/services/usage/glm.js");
const { getDeepseekUsage } = await load("open-sse/services/usage/deepseek.js");
const { AI_PROVIDERS, USAGE_APIKEY_PROVIDERS, getProviderByAlias } = await load("src/shared/constants/providers.js");

const read = { codex: () => getCodexUsage("fake", here), glm: () => getGlmUsage("fake", "glm", here), deepseek: () => getDeepseekUsage("fake", here) };
const w = (used_percent, reset_at) => ({ used_percent, reset_at });
const bodies = {
  codex: [
    {}, [], 5, "x", { plan_type: "plus", rate_limit: { primary_window: w(12.5, 1790000000), secondary_window: w(80, 1790000000000), limit_reached: false } },
    { summary: { plan: "team" }, rate_limits: { primary: { percent_used: "33", resets_at: "1790000000" }, secondary: { percent_used: "x", resetAt: "2027-01-01T00:00:00Z" } } },
    { rate_limits_by_limit_id: { codex: { primary: w(150, 0) }, code_review: { primary: w(-5, null) }, spark: { rate_limit: { primary_window: w(1), limit_reached: true } } } },
    { rate_limit: { rate_limit: { primary: w(7), limit_reached: true }, secondary: w(9) } },
    { rate_limit: { limit_reached: true, primary_window: null }, code_review_rate_limit: { primary_window: w(3, 1790000000.5) }, spark_rate_limit: { secondary: w(4) } },
    { review_rate_limit: { primary: w(5) }, gpt_5_3_codex_spark_rate_limit: { primary: w(6) } },
    { additional_rate_limits: [null, { id: "other" }, { limit_name: "Codex_Review", rate_limit: { primary_window: w(21) } }, { metered_feature: "GPT-5.3-Codex-Spark", rate_limit: { primary_window: w(22), secondary_window: w(23) } }] },
    { rate_limit: { primary: w(1, "2027-01-01T00:00:00.5Z"), secondary: w(2, "2027-01-01T07:00:00+00:00") } }, { rate_limit: { primary: w(1, "soon") } },
    { rate_limits_by_limit_id: [], additional_rate_limits: "x", rate_limit: [w(1)] }, { rate_limit: "text" }, { rate_limit: { primary: "text", secondary: 5 } },
    { rate_limit_reset_credits: { available_count: 2 } }, { rate_limit_reset_credits: { available_count: "3" } }, { rate_limit_reset_credits: { available_count: -1 } },
    { rate_limit: { primary: { used_percent: null, percent_used: 44, reset_at: null, resets_at: 1790000000 } } }, { plan_type: 5 },
  ],
  glm: [
    {}, null, 5, { data: null }, { data: { level: "PRO", limits: [{ type: "TOKENS_LIMIT", unit: 3, number: 5, percentage: 40, nextResetTime: 1790000000000 }, { type: "TOKENS_LIMIT", unit: 6, number: 1, percentage: "12.5" }] } },
    { data: { level: "lite", limits: [{ type: "CREDIT_LIMIT", number: 9, percentage: 130 }, { type: "TOKENS_LIMIT", unit: 1 }, { type: "TIME_LIMIT", percentage: 1 }, null, 5] } },
    { data: { level: 5, limits: [{ type: "CREDIT_LIMIT", percentage: "x", nextResetTime: "1790000000000" }, { type: "CREDIT_LIMIT", unit: 3, percentage: null }] } }, { data: { level: "éCOLE", limits: "x" } }, { data: { limits: [{ type: "TOKENS_LIMIT", unit: "3", number: 5 }] } },
  ],
  deepseek: [
    {}, [], null, 5, "x", { is_available: true, balance_infos: [{ currency: "usd", total_balance: "10.50", granted_balance: "0", topped_up_balance: "10.50" }, { currency: "CNY", total_balance: "0.00" }] },
    { is_available: false, balance_infos: [{ currency: "USD", total_balance: "-1" }] }, { isAvailable: true, balance_infos: [{ currency: "EUR", totalBalance: 3 }, null, 5, { currency: 5 }, { currency: "" }] }, { balance_infos: "x" },
  ],
};
const cases = [];
for (const [provider, list] of Object.entries(bodies)) {
  const answers = list.map((body) => [200, JSON.stringify(body)]);
  for (const status of [400, 401, 403, 429, 500, 503]) answers.push([status, "denied"]);
  answers.push([500, ""], [500, "é".repeat(130)]);
  for (const [status, text] of answers) {
    next = { status, text };
    try {
      cases.push({ provider, status, text, answer: JSON.stringify(await read[provider]()) });
    } catch (error) {
      throw new Error(`${provider} ${text}: ${error.message}`);
    }
  }
}

if (asked !== cases.length) throw new Error(`${asked} requests arrived here, not ${cases.length}`);

const ui = {};
for (const id of Object.keys(AI_PROVIDERS).sort()) {
  const entry = getProviderByAlias(id) ?? AI_PROVIDERS[id];
  ui[id] = { name: entry.name ?? id, ...(USAGE_APIKEY_PROVIDERS.includes(id) ? { usage: true } : {}) };
}
for (const entry of Object.values(AI_PROVIDERS)) if (entry.alias && !ui[entry.alias]) ui[entry.alias] = { name: getProviderByAlias(entry.alias).name };

const { AI_MODELS } = await load("src/shared/constants/models.js");
const catalog = JSON.parse(readFileSync(path.join(root, "rust/nr-catalog/data/provider_registry.normalized.json"), "utf8"));
const listed = new Map();
for (const { provider, model, name } of AI_MODELS) listed.set(provider, [...(listed.get(provider) ?? []), [model, name]]);
const groups = [...listed].map(([provider, models]) => {
  const own = catalog.providers.find((entry) => entry.id === (catalog.aliases[provider] ?? provider))?.models ?? [];
  if (JSON.stringify(own.map(({ id, name }) => [id, name])) === JSON.stringify(models)) return provider;
  if (own.length) throw new Error(`${provider}: the Rust catalog has other models, generate it again`);
  return { provider, models };
});

let stale = 0;
for (const [name, value] of [["nr_quota_cases.json", cases], ["provider_ui.json", ui], ["ui_model_groups.json", groups]]) {
  const file = path.join(root, "rust/app/src/units", name);
  const text = `${JSON.stringify(value, null, 1)}\n`;
  if (process.argv.includes("--check")) stale += readFileSync(file, "utf8") === text ? 0 : 1;
  else writeFileSync(file, text);
}
process.stdout.write(`QUOTA CASES ${stale ? "STALE" : "OK"}: ${cases.length} answers, ${Object.keys(ui).length} names\n`);
process.exit(stale ? 1 : 0);
