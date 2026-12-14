// D1 differential harness: the ORIGINAL static capability resolver
// (open-sse/providers/capabilities.js: getCapabilitiesForModel, aggregateComboCapabilities,
// isGemini4Model; pricing.js matchPattern; visionPatterns.js looksLikeVisionModel) with both
// DB-backed sources UNSET, versus the Rust port (rust/nr-catalog examples/d1_capabilities.rs).
//
// Usage (from rust/testkit): node --import ./d1-loader-register.mjs d1-capabilities-diff.mjs
//                          node --import ./d1-loader-register.mjs d1-capabilities-diff.mjs --selftest
// a3-loader-register.mjs is NOT enough: it lacks the `@/` directory-import hook the module
// graph needs. The corpus is enumerated from the checked-in artifact (provider ids, aliases and
// model ids) and from the PATTERN_CAPABILITIES strings; every EXPECTED value comes from the
// original functions, never from the artifact. Each result is compared as JSON text, so the
// key order of every returned object is part of the proof.
// `--selftest` compares the original with itself (must pass) and then with one deliberately
// mutated line (must fail): it proves the comparison is live.
// No database, no network, no credentials: these are pure table lookups.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error(
    "Usage (from rust/testkit): node --import ./d1-loader-register.mjs d1-capabilities-diff.mjs [--selftest]",
  );
  process.exit(2);
}

const selftest = process.argv.includes("--selftest");
const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const realHome = process.env.HOME;
const scratch = mkdtempSync(path.join(scratchRoot, "d1-caps-"));
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
// No network, ever.
globalThis.fetch = () => Promise.reject(new Error("offline"));

const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const artifact = JSON.parse(
  readFileSync(path.join(repo, "rust/nr-catalog/data/provider_registry.normalized.json"), "utf8"),
);

const { getCapabilitiesForModel, aggregateComboCapabilities, isGemini4Model, PATTERN_CAPABILITIES } =
  await load("open-sse/providers/capabilities.js");
const { matchPattern } = await load("open-sse/providers/pricing.js");
const { looksLikeVisionModel } = await load("open-sse/providers/visionPatterns.js");

// ---------------------------------------------------------------- corpus
const resolveCases = [];
const addResolve = (p, m, cp = p ?? null) => resolveCases.push({ p, m, cp });

// A. Every static model under its provider id and every alias (the artifact enumerates them).
for (const provider of artifact.providers) {
  for (const key of [provider.id, ...provider.aliases]) {
    for (const model of provider.models) {
      addResolve(key, model.id, provider.id);
    }
  }
}
// A2. catalogProvider differing from the provider argument (unobservable today, pinned anyway).
for (const provider of artifact.providers.slice(0, 25)) {
  const first = provider.models[0];
  if (first) {
    addResolve(provider.id, first.id, provider.aliases[0] ?? provider.id);
    addResolve(null, first.id, provider.id);
  }
}
const countA = resolveCases.length;

// B. One synthetic match and one one-character near-miss per PATTERN rule.
const nearMiss = (probe, pattern) => {
  const literals = pattern.split("*").filter((segment) => segment.length > 0);
  if (literals.length === 0) return "x";
  const target = literals.reduce((longest, segment) => (segment.length > longest.length ? segment : longest));
  const offset = pattern.indexOf(target) + (target.length >> 1);
  return probe.slice(0, offset) + (probe[offset] === "0" ? "1" : "0") + probe.slice(offset + 1);
};
for (const { pattern } of PATTERN_CAPABILITIES) {
  const probe = pattern.split("*").join("x");
  addResolve(null, probe);
  addResolve("openai-compatible-x", probe);
  addResolve(null, `vendor/${probe}`);
  addResolve(null, nearMiss(probe, pattern));
  addResolve("commandcode", probe);
  addResolve("codex", probe);
  addResolve("kimi", probe);
}
const countB = resolveCases.length - countA;

// C. Boundaries of the resolver itself.
const boundaryModels = [
  "/", "//", "a/", "/b", "a//b", "a/b/c", "glm-5-2", "GLM-5-2", "glm-5-2-fast", "zai-org/glm-5-2",
  "glm-55-2", "glm-5-23", "glm-5-2x", "glm--5-2", "glm-5", "glm-5.2", "Glm-4-6", "glm-٥-٢",
  "glm-5-2\n", "CLAUDE-OPUS-5", "GPT-5.5", "Kimi-K3", "claude\nopus", "x\rclaude", "hy3\u2028",
  "gpt\u2029-5", "claude\r\n", "hy3\r", "o1\n", "ſonar-pro", "kımi-k3", "\u212Aimi-k3",
  "claude\u00A0opus", "claude\u2011opus", "\u0130", "glm-5-\u0130", "claude-opus-5\u{1F600}",
  "gpt-4o\u00E9", "gpt-4o\u4E2D\u6587", "\uFF47\uFF50\uFF54-5", "  claude  ", "claude ",
  " a(b)c", "gpt-5.*", "x^y$", "gpt-4.1|z", "claude\\opus", "[claude]", "gpt-5+mini", "gpt$",
  "gpt-5.4-mini", "gpt-5.4-nano", "gpt-5.4-mini-preview", "gpt-6-image", "gpt-6image", "gpt-6ximage",
  "o1-mini", "o1", "o3-mini", "deepseek-v4.1-flash", "deepseek-v4-flash", "deepseek-reasoner",
  "deepseek-r1", "deepseek-chat", "deepseek-coder", "minimax-image-01", "qwen3-vl-plus",
  "qwen-coder-turbo", "Qwen-Max", "qwen3.5-plus", "llama-4-scout", "llama-3-70b", "mistral-large-latest",
  "mistral-small", "codestral-latest", "command-a-vision", "command-r", "sonar-pro", "pplx-7b",
  "perplexity/sonar", "laguna-s-2.1:free", "poolside/laguna-s-2.1-free", "laguna-xs", "muse-spark-1",
  "hunyuan-t1", "hy3-preview", "step-3", "nemotron-4", "ling-1t", "grok-4.7", "grok-code-fast",
  "gemma-3", "nanobanana-2", "mimo-v2.6-pro", "GLM-4.6V", "glm-5v-turbo", "bar-2.5v-x", "gpt-4v",
  "llava-13b", "pixtral-12b", "internvl-2", "cogvlm2", "minicpm-v-3", "moondream2", "idefics2",
  "fuyu-8b", "qwen3-vl-plus", "m-omni-9", "vision-pro", "visual", "vlm", "vl", "v", "vlon", "visionary",
  "tts-1", "whisper-1", "speech-2", "audio-pro", "voice-1", "text-embed-3", "rerank-v2", "guard-3",
  "moderation-latest", "flux-dev", "dall-e-3", "sdxl-1", "diffusion-xl", "nanobanana-pro",
  "stable-image-xl", "gen3_image", "gen33_image", "genx_image", "imagine-1", "t2v-turbo", "i2v-1",
  "my-image", "image", "img", "ximg", "imgx", "my_vision_x", "my-vision-x", "my.vision.x",
  "totally-unknown-id", "mystery-machine", "12345", " ", "\t", "\n", "undefined", "null", "0",
  "true", "false", "NaN", "__proto__", "hasOwnProperty", "defineProperty", "m__proto__",
];
for (const model of boundaryModels) {
  addResolve(null, model);
  addResolve("codex", model);
  addResolve("commandcode", model);
  addResolve("nvidia", model);
  addResolve("", model);
  const base = model.includes("/") ? model.split("/").pop() : model;
  addResolve("codex", `sub/${model}`);
  if (base !== model) addResolve("codex", base);
}
// provider-override vs exact precedence, prefixed ids under a provider table.
for (const [p, m] of [
  ["codex", "gpt-5.6-sol"], ["codex", "sub/gpt-5.6-sol"], ["codex", "gpt-6-astra[1m]"], ["cx", "gpt-6-astra[1m]"],
  ["kiro", "auto"], ["kiro", "gpt-5.6-sol-thinking-agentic"], ["devin-cli", "gpt-5.4-high"], ["dv", "gpt-5.4-high"],
  ["devin", "gpt-5.5-low"], ["minimax-code", "MiniMax-M3"], ["minimax-code-global", "MiniMax-M2.7-highspeed"],
  ["nvidia", "nvidia/nemotron-3.5-bolt-e4b"], ["nvidia", "nemotron-3.5-bolt-e4b"], ["nvidia", "x/nvidia/nemotron-3.5-bolt-e4b"],
  ["codebuddy-cn", "glm-5.2"], ["codebuddy-cn", "glm-5.1"], ["unrelated-provider", "glm-5.2"], [null, "glm-5.2"],
  ["codebuddy-cn", "vendor/glm-5.2"], ["opencode-go", "glm-5.3-flash"], ["opencode", "glm-5.3-flash"],
  ["github", "claude-haiku-5.5"], ["opencode-go", "claude-haiku-5.5"], ["mistral", "mistral-large-latest"],
  ["mistral", "mistral-large-4-0"], ["qoder", "auto"], ["qoder", "dmodel"], ["qoder-cn", "kmodel"],
  ["qoder", "vendor/smodel"], ["qoder", "GLM-5.2"], ["poolside", "laguna-s-2.1"], ["ollama", "deepseek-v4.1-flash:cloud"],
  ["alitp-intl", "qwen4-max"], ["qwencloud", "qwen3.7-max"], ["nous", "meituan/longcat-2.0:free"],
  ["sensenova-intl", "sensenova-6.8-flash-lite"], [null, "sensenova-6.8-flash-lite"], ["unrelated", "sensenova-6.8-flash"],
  ["commandcode", "claude-haiku-5-5"], ["cmc", "claude-haiku-5-5"], ["commandcode", "x/claude-haiku-5-5"],
  ["commandcode", "CLAUDE-HAIKU-5-5"], ["commandcode", "claude-haiku-5-6"], ["cmc", "claude-opus-5"],
  ["commandcode", "kimi-k3"], ["cmc", "glm-5.2"], ["commandcode", "commandcode/claude-haiku-5-5"],
]) {
  addResolve(p, m);
}
// CommandCode text-only denylist: every entry directly, by base name, vendor-prefixed, uppercased.
for (const entry of artifact.capabilities.commandcodeTextOnly) {
  const base = entry.includes("/") ? entry.slice(entry.lastIndexOf("/") + 1) : entry;
  for (const p of ["commandcode", "cmc"]) {
    for (const m of [entry, base, `Vendor/X/${entry}`, entry.toUpperCase(), `/${base}`, `${base}x`, `x${base}`, `${base}/`]) {
      addResolve(p, m);
    }
  }
}
// Object.prototype members as table keys (the tables are plain objects).
const PROTO = [
  "constructor", "__defineGetter__", "__defineSetter__", "hasOwnProperty", "__lookupGetter__",
  "__lookupSetter__", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString", "toString", "valueOf", "__proto__",
];
const FUNCTION_MEMBERS = ["name", "length", "prototype", "call", "apply", "bind"];
const protoCases = [];
const protoModels = [
  ...PROTO,
  ...FUNCTION_MEMBERS,
  `kimi/${PROTO[9]}`,
  `x/${PROTO[0]}`,
  `claude-opus-5/${FUNCTION_MEMBERS[3]}`,
  `vl-${PROTO[10]}`,
];
for (const p of [null, "", "codex", "commandcode", "cmc", ...PROTO]) {
  for (const m of protoModels) {
    // Every case is compared; `protoCases` only counts them for the report.
    addResolve(p, m);
    protoCases.push({ p, m });
  }
}
const countC = resolveCases.length - countA - countB;

// E. matchPattern directly: every table pattern and synthetic patterns over special ids.
const patterns = [
  ...PATTERN_CAPABILITIES.map((entry) => entry.pattern),
  "", "*", "**", "***", "a*", "*a", "a*b*c", "*a*a*", "a(b)*", "*deepseek-v4.*", "x*", "*x", "ab*ab", "*ab*ab*",
];
const matchModels = [
  ...boundaryModels.filter((model) => model.length > 0 && !model.includes("\u2028") && !model.includes("\u2029")),
  "hy3\u2028x", "hy3\u2028", "x\u2028hy3", "a\u2029b*a*c", "a\nb*a*c", "x\rb", "b\r", "a\rb", "\r", "\n", "a\r\nb",
  "claude\nopus", "claude\n", "\nclaude", "claude\r", "hy3\r", "claude\u2028", "claude\u2029", "x\u2028claude",
];
const matchCases = [];
for (const pattern of patterns) {
  for (const model of matchModels) matchCases.push({ pattern, model });
}

// F. looksLikeVisionModel directly.
const visionCases = matchModels.filter((model) => !model.includes("\u2028") && !model.includes("\u2029"));

// G. isGemini4Model directly.
const geminiCases = [
  "gemini-4", "gemini-4-pro", "google/gemini-4", "a/gemini-4", "GEMINI-4-hydrogen", "gemini-4.", "gemini-4-", "gemini-40",
  "xgemini-4", "gemini-4x", "gemini-3-pro", "gemini-4\u00E9", "\u212Aemini-4", "gemini-4\n", "gg/gemini-4", "gemini-4.5",
  "gemini-4X", "gemini-4/pro", "", "/", "vendor/gemini-4-preview",
];

// H. getThinkingLevels(provider, model): the whole resolver corpus (same cases) plus its own
// boundaries: the "(level)" suffix strip, the ag -> antigravity alias, the kiro effort path,
// the codex per-model table, provider-qualified pattern rules, openai-compatible nodes.
const { getThinkingLevels } = await load("open-sse/providers/thinkingLevels.js");
const thinkingCases = resolveCases.map(({ p, m }) => ({ p, m }));
const thinkingProviders = [
  null, "ag", "kiro", "kr", "codex", "cx", "antigravity", "codebuddy-cn", "codebuddy-intl", "opencode", "minimax-code",
  "minimax-code-global", "openai-compatible-demo", "openai-compatible-x", "deepseek", "openai", "google", "commandcode",
];
const thinkingModels = [
  "deepseek/deepseek-v4-flash(low)", "gpt-5.6-sol(ultra)", "gpt-5.6-sol (ultra)  ", "x(a)(b)", "x(a", "x)", "(low)", "(a) (b)",
  "claude-opus-4-6(high)", "claude-opus-4.6 ", "claude-sonnet-4-5-20250929", "CLAUDE-OPUS-4.7", "claude-opus-5-5", "claude-haiku-4-5",
  "claude-sonnet-4-7", "claude-opus-4-5-20250929", "claude-opus-3", "claude-sonnet-4-6", "claude-haiku-4-1", "claude-4-5",
  "gpt-6-sol", "gpt-6-sol[1m]", "gpt-6.1-sol", "gpt-6.2-sol", "gpt-5.6-sol[1m]", "gpt-5.6-sol-review", "gpt-5.6-terra", "gpt-6-luna",
  "gpt-6-astra[1m]", "gpt-5.6-luna-review", "gpt-5.6-sol-thinking", "gpt-5.6-sol(ultra)", "gpt-5.5", "gpt-6", "gpt-6x", "gpt-6.1-sol",
  "gpt-6.1-sol[1m]", "x/gpt-5.6", "gpt-5.6-mini", "gpt-60", "gpt-5.60", "gpt-5.6.1", "gpt5.6",
  "gemini-4-neon", "gemini-4-hydrogen", "gemini-4", "google/gemini-4-pro", "gemini-3-pro", "gemini-2.5-pro", "gemini-2.5-flash",
  "kimi-k3", "mimo-v2.6-flash", "mimo-v2.5-pro", "MiniMax-M3.1-Flash-Preview", "MiniMax-M3", "MiniMax-M2.7", "hy4-preview", "hy3",
  "deepseek-v4.1-flash-free", "deepseek-v4-pro", "deepseek-v4.1-flash", "glm-5.3-flash", "glm-5.2", "kimi-k2.8-preview", "union-alpha",
  "qwen3-max", "step-3", "hunyuan-t1", "llama-4", "gpt-4o", "o3", "o1-mini", "claude-3-opus", "glm-4.6v", "nemotron-4", "sonar-pro",
  "mimo-v2.6-flash-free", "deepseek-v4.1-flash-free", "us.anthropic.claude-sonnet-4-5", "openai/gpt-5.6", "GPT-5.6-SOL(ULTRA)",
  // kiro effort path: a second well-formed `claude` after a malformed one, 20-digit numbers,
  // shapes where the regex backtracks to "no minor", NEL (not JS whitespace) after a suffix.
  "claude.opus4.claude.opus.4.7", "claude.x.claude.opus.4.7", "claude-opus-99999999999", "claude-opus-4-99999999999",
  "claude-opus-04-7", "claude.opus.4.5x", "claude.opus.4.56x7", "claude.45x", "claude.opus4.5", "claude.4a.5", "claude.3.opus",
  "claude.opus.4.x", "claude.opus.4.5.3.2", "claude.op\u00E9.4.5", "xgpt.5.6", "a/gpt.5.6.1", "gpt.5.60", "gpt-5.60", "gpt-6.0",
  "gpt-5.6-sol(ultra)\u0085", "gpt-5.6-sol(ultra)\u00A0", "gpt-5.6-sol (ultra) \u2028", "deepseek-v4-flash(low)(high)",
];
for (const m of thinkingModels) {
  for (const p of thinkingProviders) thinkingCases.push({ p, m });
}

// I. aggregateComboCapabilities: static pairs and triples, nesting, depth guard, overrides.
const byId = Object.fromEntries(artifact.providers.map((provider) => [provider.id, provider]));
const ids = (providerId) => (byId[providerId]?.models ?? []).slice(0, 3).map((model) => `${providerId}/${model.id}`);
const aggregateCases = [];
const addAggregate = (models, lookup = null, override = null, depth = 0) =>
  aggregateCases.push({ models, lookup, override, depth });
for (const providerId of [
  "openai", "anthropic", "google", "deepseek", "xai", "kimi", "glm", "qwen", "mistral", "codex", "commandcode",
]) {
  for (const fullId of ids(providerId)) addAggregate([fullId]);
}
const families = [
  ["openai", "anthropic"],
  ["anthropic", "openai", "google"],
  ["deepseek", "xai"],
  ["kimi", "glm", "qwen"],
  ["google", "openai"],
  ["codex", "anthropic"],
  ["mistral", "xai", "google"],
  ["commandcode", "openai"],
];
for (const members of families) {
  addAggregate(
    members.map(
      (providerId, index) =>
        ids(providerId)[index % Math.max(1, ids(providerId).length)] ?? `${providerId}/none`,
    ),
  );
}
for (const bare of [
  "gpt-image-1",
  "claude-opus-5",
  "glm-5.2",
  "kimi-k3",
  "union-alpha",
  "no-such-combo",
  "sonar-pro",
  "gpt-4v",
]) {
  addAggregate([bare]);
  addAggregate([bare, "openai/gpt-5.5"]);
  addAggregate(["openai/gpt-5.5", bare, "anthropic/claude-opus-5"]);
}
addAggregate([]);
addAggregate(["openai/gpt-5.5"], null, null, 7);
addAggregate(["nested"], { nested: ["openai/gpt-5.5", "anthropic/claude-opus-5"] });
addAggregate(["nested", "google/gemini-3-pro"], { nested: ["deepseek/deepseek-chat", "kimi/kimi-k3"] });
addAggregate(["outer"], { outer: ["inner"], inner: ["openai/gpt-5.5"] });
addAggregate(["outer"], { outer: ["inner", "google/gemini-3-pro"], inner: [] });
addAggregate(["empty"], { empty: [] });
addAggregate(["selfloop"], { selfloop: ["selfloop"] });
addAggregate(["a"], { a: ["b"], b: ["a"] });
addAggregate(["plain-model"], { "plain-model": "openai/gpt-5.5" });
addAggregate(["x/y"], { "x/y": ["openai/gpt-5.5"] });
// Override deltas on the second member of one pair: ToNumber of every JSON shape a limit can take.
const PAIR = ["openai/gpt-5.5", "anthropic/claude-opus-5"];
const pairWith = (delta) => addAggregate(PAIR, null, { [PAIR[1]]: delta });
pairWith({ vision: true, contextWindow: 128000 });
pairWith({ contextWindow: "128000" });
pairWith({ contextWindow: null, maxOutput: "abc" });
pairWith({ tools: 0 });
pairWith({ tools: "0" });
pairWith({ vision: "yes", pdf: 1 });
pairWith({ thinkingFormat: "custom", reasoning: 1, thinkingCanDisable: 0, thinkingRange: { min: 1 } });
pairWith({ contextWindow: "0x4000", maxOutput: " 1e3 " });
pairWith({ contextWindow: true, maxOutput: [200000] });
pairWith({ contextWindow: {}, maxOutput: "Infinity" });
pairWith({ contextWindow: "-0", maxOutput: "1.5" });
pairWith({ contextWindow: "128000.0", maxOutput: 128000.0 });
pairWith({ contextWindow: "", maxOutput: "   " });
pairWith({ contextWindow: "0b101", maxOutput: "0o17" });
pairWith({ contextWindow: "inf", maxOutput: "nan" });
pairWith({ contextWindow: "128_000", maxOutput: "12 8000" });
pairWith({ brandNew: 7 });
pairWith({ contextWindow: "+128000", maxOutput: ".5" });
pairWith({ contextWindow: "128000\n", maxOutput: "\u00A0128\u00A0" });
pairWith({ contextWindow: "0X10", maxOutput: "1e" });
addAggregate(["openai/gpt-5.5"], null, { "openai/gpt-5.5": {} });
addAggregate(["nested"], { nested: ["anthropic/claude-opus-5"] }, { nested: { vision: true, contextWindow: 999 } });
addAggregate(["nested"], { nested: [] }, { nested: { reasoning: true } });
addAggregate(["nosuch"], { other: ["openai/gpt-5.5"] }, { nosuch: { tools: false } });
addAggregate(["vendor/sonar-pro", "pplx/sonar", "perplexity/sonar-pro", "llama-4-scout", "llama/gpt-4"]);
addAggregate(["commandcode/anything", "openai/gpt-5.5"], null, { "commandcode/anything": { maxOutput: "7" } });

// ---------------------------------------------------------------- original
const thrown = [];
const original = { resolve: [], match: [], vision: [], gemini4: [], thinking: [], aggregate: [] };
const keptResolve = [];
for (const [index, { p, m, cp }] of resolveCases.entries()) {
  try {
    original.resolve.push(JSON.stringify(getCapabilitiesForModel(p, m, cp)));
    keptResolve.push(index);
  } catch (error) {
    thrown.push({ index, p, m, error: `${error.name}: ${error.message}` });
  }
}
for (const { pattern, model } of matchCases) original.match.push(matchPattern(pattern, model) === true);
for (const model of visionCases) original.vision.push(looksLikeVisionModel(model) === true);
for (const model of geminiCases) original.gemini4.push(isGemini4Model(model) === true);
const thinkingThrown = [];
const keptThinking = [];
for (const [index, { p, m }] of thinkingCases.entries()) {
  try {
    original.thinking.push(JSON.stringify(getThinkingLevels(p, m)));
    keptThinking.push(index);
  } catch (error) {
    thinkingThrown.push({ index, p, m, error: `${error.name}: ${error.message}` });
  }
}
const aggregateThrown = [];
const keptAggregate = [];
for (const [index, { models, lookup, override, depth }] of aggregateCases.entries()) {
  const resolveCaps = override ? (fullId) => override[fullId] : null;
  try {
    original.aggregate.push(JSON.stringify(aggregateComboCapabilities(models, lookup, resolveCaps, depth)));
    keptAggregate.push(index);
  } catch (error) {
    aggregateThrown.push({ index, models, error: `${error.name}: ${error.message}` });
  }
}

// ---------------------------------------------------------------- Rust probe
const specFile = path.join(scratch, "spec.json");
const rustFile = path.join(scratch, "rust.json");
writeFileSync(
  specFile,
  JSON.stringify({
    resolve: keptResolve.map((index) => resolveCases[index]),
    match: matchCases,
    vision: visionCases,
    gemini4: geminiCases,
    thinking: keptThinking.map((index) => thinkingCases[index]),
    aggregate: keptAggregate.map((index) => aggregateCases[index]),
  }),
);

const cargo = process.env.CARGO || "cargo";
const cargoArgs = [
  "run",
  "--quiet",
  "--manifest-path",
  path.join(repo, "rust/nr-catalog/Cargo.toml"),
  "--example",
  "d1_capabilities",
  "--",
  specFile,
  rustFile,
];
const run = spawnSync(
  cargo,
  cargoArgs,
  // The Rust toolchain needs the real HOME (rustup); the probe reads only the spec file.
  { encoding: "utf8", env: { ...process.env, HOME: realHome }, maxBuffer: 256 * 1024 * 1024 },
);

function compare(rust) {
  // Inputs per group, in comparison order (the groups the original threw for are excluded).
  const lists = {
    resolve: keptResolve.map((index) => resolveCases[index]),
    match: matchCases,
    vision: visionCases,
    gemini4: geminiCases,
    thinking: keptThinking.map((index) => thinkingCases[index]),
    aggregate: keptAggregate.map((index) => aggregateCases[index]),
  };
  const report = {};
  let mismatches = 0;
  for (const key of Object.keys(lists)) {
    const expected = original[key];
    const actual = rust[key];
    const diffs = [];
    if (!Array.isArray(actual) || actual.length !== expected.length) {
      const rustCases = Array.isArray(actual) ? actual.length : null;
      mismatches += Math.max(expected.length, rustCases ?? 0);
      report[key] = { cases: expected.length, rust_cases: rustCases, mismatches: "length differs", diffs };
      continue;
    }
    let groupMismatches = 0;
    expected.forEach((value, index) => {
      if (value === actual[index]) return;
      groupMismatches += 1;
      if (diffs.length < 10) diffs.push({ index, input: lists[key][index], original: value, rust: actual[index] });
    });
    mismatches += groupMismatches;
    report[key] = { cases: expected.length, mismatches: groupMismatches, diffs };
  }
  return { mismatches, report };
}

let exitCode = 1;
const corpusCounts = () => ({
  resolve: original.resolve.length,
  match: matchCases.length,
  vision: visionCases.length,
  gemini4: geminiCases.length,
  thinking: original.thinking.length,
  aggregate: original.aggregate.length,
});
const totalCases = () => Object.values(corpusCounts()).reduce((sum, count) => sum + count, 0);
if (run.status !== 0) {
  console.error(`rust probe failed:\n${run.stdout}\n${run.stderr}`);
} else {
  const rust = JSON.parse(readFileSync(rustFile, "utf8"));
  const live = compare(rust);
  if (selftest) {
    // Original vs original must pass; one mutated line must fail.
    const identity = compare(structuredClone(original));
    const mutated = structuredClone(original);
    const first = mutated.resolve[0];
    mutated.resolve[0] = first.replace('"vision":false', '"vision":true').replace('"tools":true', '"tools":false');
    const detected = compare(mutated);
    const mutatedNowDiffers = mutated.resolve[0] !== first;
    const ok = identity.mismatches === 0 && detected.mismatches >= 1 && mutatedNowDiffers;
    console.log(
      JSON.stringify(
        {
          selftest: ok ? "PASS" : "FAIL",
          identity_mismatches: identity.mismatches,
          mutation_detected_mismatches: detected.mismatches,
          mutation_changed_line: mutatedNowDiffers,
          corpus: corpusCounts(),
          original_threw: thrown,
          original_thinking_threw: thinkingThrown,
          original_aggregate_threw: aggregateThrown,
          scratch,
        },
        null,
        2,
      ),
    );
    exitCode = ok ? 0 : 1;
  } else {
    exitCode = live.mismatches === 0 ? 0 : 1;
    const compared = totalCases();
    console.log(
      JSON.stringify(
        {
          verdict:
            live.mismatches === 0
              ? `PASS ${compared}/${compared} byte-exact`
              : `FAIL ${live.mismatches} mismatches`,
          corpus: {
            resolve_total: resolveCases.length,
            resolve_static_models: countA,
            resolve_pattern_probes: countB,
            resolve_boundaries_denylist_prototype: countC,
            resolve_compared: original.resolve.length,
            match_pattern: matchCases.length,
            looks_like_vision: visionCases.length,
            is_gemini4: geminiCases.length,
            thinking_total: thinkingCases.length,
            thinking_compared: original.thinking.length,
            aggregate_total: aggregateCases.length,
            aggregate_compared: original.aggregate.length,
          },
          original_threw: thrown,
          original_thinking_threw: thinkingThrown,
          original_aggregate_threw: aggregateThrown,
          groups: live.report,
          scratch,
        },
        null,
        2,
      ),
    );
  }
}
process.exit(exitCode);
