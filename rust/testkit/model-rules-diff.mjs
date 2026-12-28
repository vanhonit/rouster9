// What a model's row changes in a request: every model of the registry with every thinking setting,
// the Claude clean-up, and the prices. Original versus the built Rust members.
//
// Build first:  rust-anything build rust/<crate>   for the four crates of `load` below.
// Usage (from rust/testkit):
//   node --no-warnings --import ./d1-loader-register.mjs model-rules-diff.mjs [--selftest]
import { createRequire } from "node:module";

globalThis.fetch = () => Promise.reject(new Error("offline"));
const require = createRequire(import.meta.url);
const selftest = process.argv.includes("--selftest");
const load = (crate) => require(`../${crate}/index.cjs`);

const { PROVIDER_MODELS } = await import("../../open-sse/config/providerModels.js");
const { PROVIDERS } = await import("../../open-sse/providers/index.js");
const { applyThinking } = await import("../../open-sse/translator/concerns/thinkingUnified.js");
const { prepareClaudeRequest } = await import("../../open-sse/translator/formats/claude.js");
const helpers = await import("../../open-sse/providers/models/helpers.js");
const pricing = await import("../../open-sse/providers/pricing.js");
const { resolveProviderAlias } = await import("../../open-sse/services/model.js");
const rust = {
  thinking: load("nr-concerns-thinking-unified"),
  claude: load("nr-formats-claude"),
  helpers: load("nr-providers-model-helpers"),
  pricing: load("nr-providers-pricing"),
};

const THINKING = [
  {},
  { thinking: { type: "disabled" } },
  { thinking: { type: "enabled", budget_tokens: 9000 } },
  { thinking: { type: "adaptive" }, output_config: { effort: "max" } },
  ...["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"].map((reasoning_effort) => ({ reasoning_effort })),
];
const FORMATS = ["openai", "claude", "openai-responses", "gemini"];

const counts = {};
const red = [];
// The members carry a RegExp as its text.
const plain = (_, value) => (value instanceof RegExp ? { $regexp: String(value) } : value);
const answer = (run) => {
  try {
    return JSON.stringify(run(), plain) ?? "undefined";
  } catch (error) {
    return `throws ${error.message}`;
  }
};
function compare(group, input, original, port) {
  counts[group] = (counts[group] ?? 0) + 1;
  const expected = answer(original);
  let actual = answer(port);
  if (selftest && counts[group] === 7) actual += " ";
  if (expected !== actual) red.push({ group, input, expected, actual });
}

const seen = new Set();
for (const [alias, models] of Object.entries(PROVIDER_MODELS)) {
  const provider = resolveProviderAlias(alias);
  for (const { id } of models) {
    if (seen.has(`${provider}/${id}`)) continue;
    seen.add(`${provider}/${id}`);
    for (const format of FORMATS) {
      for (const setting of THINKING) {
        const body = () => ({ model: id, max_tokens: 4000, messages: [{ role: "user", content: "hi" }], ...structuredClone(setting) });
        compare("thinking", [provider, id, format, setting],
          () => applyThinking(format, id, body(), provider),
          () => rust.thinking.applyThinking(format, id, body(), provider));
      }
    }
    for (const setting of THINKING.slice(0, 4)) {
      const body = () => ({
        model: id, max_tokens: 900000, messages: [{ role: "user", content: "hi" }],
        output_config: { effort: "high" }, tool_choice: { type: "any" }, ...structuredClone(setting),
      });
      compare("claude", [provider, id, setting],
        () => prepareClaudeRequest(body(), provider),
        () => rust.claude.prepareClaudeRequest(body(), provider));
    }
    compare("family", [id], () => helpers.opencodeFamilyFormats(id), () => rust.helpers.opencodeFamilyFormats(id));
    for (const name of [provider, alias]) {
      compare("price", [name, id], () => pricing.getPricingForModel(name, id), () => rust.pricing.getPricingForModel(name, id));
    }
  }
}
for (const id of ["musespark-9", "muse_ember-2", "MUSE-EMBER-1.1", "musember", "muse--ember"]) {
  compare("family", [id], () => helpers.opencodeFamilyFormats(id), () => rust.helpers.opencodeFamilyFormats(id));
}

const kinds = new Map();
for (const row of red) {
  const kind = `${row.group} ${row.input[0]}`;
  if (!kinds.has(kind)) kinds.set(kind, { count: 0, row });
  kinds.get(kind).count += 1;
}
for (const [kind, { count, row }] of [...kinds].slice(0, 14)) {
  console.log(`RED ${kind} (${count}) ${JSON.stringify(row.input)}\n  node ${row.expected.slice(0, 260)}\n  rust ${row.actual.slice(0, 260)}`);
}
const total = Object.values(counts).reduce((sum, count) => sum + count, 0);
const enough = seen.size > 1000 && Object.keys(PROVIDERS).length > 100 && ["thinking", "claude", "family", "price"].every((group) => counts[group] > 500);
if (selftest) {
  const caught = red.length >= 4;
  console.log(caught ? "SELFTEST PASS: a changed answer is seen" : "SELFTEST FAIL");
  process.exit(caught ? 0 : 1);
}
console.log(`MODELS ${red.length || !enough ? "FAIL" : "PASS"} ${total - red.length}/${total} ${JSON.stringify(counts)} models ${seen.size}`);
process.exit(red.length || !enough ? 1 : 0);
