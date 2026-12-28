#!/usr/bin/env node
/** Generate the safe, deterministic Rust provider catalog artifact. */
/**
 * Usage (from rust/testkit): node --import ./d1-loader-register.mjs ../tools/generate-provider-registry.mjs [output.json]
 * The uiProviders section imports src/shared/constants/providers.js, which uses the jsconfig
 * `@/` and `open-sse` specifiers, so the d1 loader hooks must resolve them; a bare
 * `node rust/tools/generate-provider-registry.mjs` no longer works.
 */

import { createHash } from "node:crypto";
import { readFile, readdir, writeFile } from "node:fs/promises";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import REGISTRY from "../../open-sse/providers/registry/index.js";
import { PROVIDERS } from "../../open-sse/providers/index.js";
import { normalizeModel, modelKind } from "../../open-sse/providers/models/schema.js";
import {
  DEFAULT_CAPABILITIES,
  MODEL_CAPABILITIES,
  PROVIDER_CAPABILITIES,
  PATTERN_CAPABILITIES,
  getCapabilitiesForModel,
} from "../../open-sse/providers/capabilities.js";
import { matchPattern } from "../../open-sse/providers/pricing.js";
import { getThinkingLevels, } from "../../open-sse/providers/thinkingLevels.js";
import {
  CODEBUDDY_STATIC_CAPABILITIES,
  getStaticCodeBuddyThinkingLevels,
} from "../../open-sse/providers/codebuddyCatalog.js";
import { getProviderModels } from "../../open-sse/config/providerModels.js";
import { AI_PROVIDERS } from "@/shared/constants/providers.js";

const GENERATOR_VERSION = "4";
const FROZEN_COMMIT = "42db4d12";
const DEFAULT_OUTPUT = new URL("../nr-catalog/data/provider_registry.normalized.json", import.meta.url);
const SOURCE_FILES = [
  "open-sse/providers/registry/index.js",
  "open-sse/providers/index.js",
  "open-sse/providers/models/schema.js",
  "open-sse/providers/capabilities.js",
  "open-sse/providers/thinkingLevels.js",
  "open-sse/providers/codebuddyCatalog.js",
  "open-sse/providers/codebuddyModelData.js",
  "open-sse/config/models.js",
  "open-sse/config/kiroConstants.js",
  "open-sse/config/providerModels.js",
  "open-sse/providers/registry/codex.js",
  "src/shared/constants/providers.js",
];
const FORBIDDEN =
  /token|password|secret|apikey|clientid|clientsecret|accesstoken|refreshtoken|url|endpoint|transport|oauth(?!th)/i;
// A count of tokens, not a credential.
const isTokenLimit = (key, value) => key === "nonStreamingHopTokens" && Number.isInteger(value);
const execFileAsync = promisify(execFile);

function outputPath() {
  const arg = process.argv[2];
  if (arg === "--help") {
    console.log(
      "Usage (from rust/testkit): node --import ./d1-loader-register.mjs ../tools/generate-provider-registry.mjs [output.json]",
    );
    process.exit(0);
  }
  if (process.argv.length > 3) throw new Error("expected at most one output path");
  return arg ? resolve(arg) : fileURLToPath(DEFAULT_OUTPUT);
}

function safeAliases(entry) {
  const aliases = [entry.alias, ...(entry.aliases || [])].filter((value) => typeof value === "string");
  return [...new Set(aliases)];
}

function safeModel(raw, providerId, providerEntryId) {
  const model = normalizeModel(raw);
  if (!model || typeof model.id !== "string" || model.id.length === 0) {
    throw new Error(`model in ${providerId} has a nonempty string id requirement`);
  }
  const kind = modelKind(model);
  const capabilities = getCapabilitiesForModel(providerId, model.id);
  const result = {
    id: model.id,
    name: model.name,
    kind,
    type: model.type ?? kind,
    contextLength: model.contextLength ?? null,
    upstreamModelId: model.upstreamModelId ?? null,
    supportedFormats: model.supportedFormats ?? null,
    targetFormat: model.targetFormat ?? null,
    params: Array.isArray(model.params) ? model.params : [],
    strip: Array.isArray(model.strip) ? model.strip : [],
    capabilities,
  };
  // The connection-driven route resolves capabilities by provider id with the id itself as
  // catalog provider (route.js 641/657), unlike the static fallback which keys the alias.
  // Stored ONLY when the by-id view differs; absence means identical to `capabilities`.
  const byId = getCapabilitiesForModel(providerEntryId, model.id, providerEntryId);
  if (JSON.stringify(byId) !== JSON.stringify(capabilities)) result.capabilitiesById = byId;
  return result;
}

function safeTransport(transport) {
  const result = {};
  if (typeof transport.id === "string") result.id = transport.id;
  if (typeof transport.format === "string") result.format = transport.format;
  if (typeof transport.thinkingFormat === "string") result.thinkingFormat = transport.thinkingFormat;
  return result;
}

function safeProvider(entry) {
  const kinds = entry.serviceKinds || entry.media?.serviceKinds || [];
  const models = Array.isArray(entry.models)
    ? entry.models.map((model) => safeModel(model, entry.alias || entry.id, entry.id))
    : [];
  const result = {
    id: entry.id,
    aliases: safeAliases(entry),
    category: entry.category ?? null,
    serviceKinds: [...kinds],
    noAuth: entry.noAuth === true,
    models,
  };
  const provider = PROVIDERS[entry.id];
  if (typeof provider?.thinkingFormat === "string") result.thinkingFormat = provider.thinkingFormat;
  if (Array.isArray(provider?.transports)) result.transports = provider.transports.map(safeTransport);
  return result;
}

// uiProviders mirrors `Object.entries(AI_PROVIDERS)` (src/shared/constants/providers.js:104)
// in its merge order (free, freeTier, oauth, apikey, webCookie). Only fields the connection
// driven /v1/models path reads: alias (getProviderAlias, route.js 497-502), serviceKinds
// (providerMatchesKinds, route.js 308-314), noAuth (FREE_PROVIDERS pseudo-connections, 417-426)
// and searchConfig/fetchConfig existence (route.js 673-689). Config contents are never emitted.
function safeUiProvider(id, entry) {
  const kinds = entry.serviceKinds;
  if (kinds != null && !(Array.isArray(kinds) && kinds.every((k) => typeof k === "string"))) {
    throw new Error(`serviceKinds in ui provider ${id} must be absent or an array of strings`);
  }
  return {
    id,
    alias: typeof entry.alias === "string" ? entry.alias : null,
    category: typeof entry.category === "string" ? entry.category : null,
    // Absent and empty both coerce to ["llm"] in providerMatchesKinds, so null encodes both.
    serviceKinds: Array.isArray(kinds) && kinds.length > 0 ? [...kinds] : null,
    noAuth: entry.noAuth === true,
    hasSearchConfig: Boolean(entry.searchConfig),
    hasFetchConfig: Boolean(entry.fetchConfig),
  };
}

function uiProvidersTable() {
  return Object.entries(AI_PROVIDERS).map(([id, entry]) => safeUiProvider(id, entry));
}

// Selectable reasoning levels per static model (route.js 666-667): the route emits
// `thinking_levels` only for non-empty arrays from getThinkingLevels(providerId, modelId),
// keyed by the registry provider id, so this table uses the same keying. Providers whose
// models all lack reasoning are omitted.
function thinkingLevelsTable(providers) {
  const table = {};
  for (const provider of providers) {
    const byModel = {};
    for (const model of provider.models) {
      const levels = getThinkingLevels(provider.id, model.id);
      if (Array.isArray(levels) && levels.length > 0) byModel[model.id] = [...levels];
    }
    if (Object.keys(byModel).length > 0) table[provider.id] = byModel;
  }
  return table;
}

// ── capabilities section (stage 3c-1) ─────
// The full STATIC resolver state of capabilities.js: DEFAULT_CAPABILITIES, MODEL_CAPABILITIES,
// PROVIDER_CAPABILITIES, PATTERN_CAPABILITIES (ordered), MODALITY_KEYS and COMMANDCODE_TEXT_ONLY.
// Objects are deep-copied via JSON so the emitted key order is the module's declaration order —
// the Rust resolver must reproduce it byte-exactly. The DB-backed sources (setCatalogSource /
// setCustomCapsSource) are deliberately NOT part of this section: the app installs them at
// startup and they are the next stage.
function deepCopy(value) {
  return JSON.parse(JSON.stringify(value));
}

// MODALITY_KEYS and COMMANDCODE_TEXT_ONLY are module-private, so they cannot be imported. Rather
// than hand-copying them (they would silently rot), re-publish them from a byte-identical copy of
// the module source: the copy differs only by appended `export {...}` lines, and its relative
// imports are rewritten to absolute file URLs, which is what a module loaded from a data: URL
// needs (no scratch file is written). Same device for the private tables of thinkingLevels.js.
async function loadPrivateThinkingConstants(repoRoot) {
  const sourcePath = resolve(repoRoot, "open-sse/providers/thinkingLevels.js");
  const source = await readFile(sourcePath, "utf8");
  const names = ["L", "FORMAT_LEVELS", "CODEX_GPT_5_6_LEVELS", "PATTERN_THINKING"];
  const missing = names.filter((name) => !new RegExp(`\\bconst ${name}\\b`).test(source));
  if (missing.length > 0) throw new Error(`thinkingLevels.js no longer declares: ${missing.join(", ")}`);
  const rewritten = source.replace(
    /from "(\.[^"]+)"/g,
    (_, specifier) => `from "${pathToFileURL(resolve(dirname(sourcePath), specifier)).href}"`,
  );
  const moduleSource = `${rewritten}\nexport { L, FORMAT_LEVELS, CODEX_GPT_5_6_LEVELS, PATTERN_THINKING };\n`;
  const moduleUrl = `data:text/javascript;base64,${Buffer.from(moduleSource, "utf8").toString("base64")}`;
  const { L, FORMAT_LEVELS, CODEX_GPT_5_6_LEVELS, PATTERN_THINKING } = await import(moduleUrl);
  return { L, FORMAT_LEVELS, CODEX_GPT_5_6_LEVELS, PATTERN_THINKING };
}

async function loadPrivateCapabilityConstants(repoRoot) {
  const sourcePath = resolve(repoRoot, "open-sse/providers/capabilities.js");
  const source = await readFile(sourcePath, "utf8");
  const missing = ["MODALITY_KEYS", "COMMANDCODE_TEXT_ONLY"].filter(
    (name) => !new RegExp(`\\bconst ${name}\\b`).test(source),
  );
  if (missing.length > 0) {
    throw new Error(`capabilities.js no longer declares: ${missing.join(", ")}`);
  }
  const rewritten = source.replace(
    /from "(\.[^"]+)"/g,
    (_, specifier) => `from "${pathToFileURL(resolve(dirname(sourcePath), specifier)).href}"`,
  );
  const moduleSource = `${rewritten}\nexport { MODALITY_KEYS, COMMANDCODE_TEXT_ONLY };\n`;
  const moduleUrl = `data:text/javascript;base64,${Buffer.from(moduleSource, "utf8").toString("base64")}`;
  const { MODALITY_KEYS, COMMANDCODE_TEXT_ONLY } = await import(moduleUrl);
  if (!Array.isArray(MODALITY_KEYS) || !MODALITY_KEYS.every((key) => typeof key === "string")) {
    throw new Error("MODALITY_KEYS must be an array of strings");
  }
  const commandcodeTextOnly = [...COMMANDCODE_TEXT_ONLY];
  if (commandcodeTextOnly.length !== COMMANDCODE_TEXT_ONLY.size) {
    throw new Error("COMMANDCODE_TEXT_ONLY did not expand into a duplicate-free list");
  }
  return { modalityKeys: [...MODALITY_KEYS], commandcodeTextOnly };
}

// Observable-behaviour cross-checks so a stale or mis-parsed private constant cannot slip through:
// every denylist entry must actually resolve text-only on the commandcode path (directly, by
// base name, and lowercased), while a control id keeps the default vision.
function validatePrivateCapabilityConstants({ modalityKeys, commandcodeTextOnly }) {
  const defaultKeys = Object.keys(DEFAULT_CAPABILITIES);
  if (new Set(modalityKeys).size !== modalityKeys.length) {
    throw new Error("MODALITY_KEYS contains duplicates");
  }
  for (const key of modalityKeys) {
    if (!defaultKeys.includes(key)) {
      throw new Error(`MODALITY_KEYS entry ${key} is not a DEFAULT_CAPABILITIES key`);
    }
  }
  for (const id of commandcodeTextOnly) {
    if (typeof id !== "string" || id.length === 0 || id !== id.toLowerCase()) {
      throw new Error(`COMMANDCODE_TEXT_ONLY entry must be a lowercase nonempty string: ${id}`);
    }
    const base = id.includes("/") ? id.slice(id.lastIndexOf("/") + 1) : id;
    for (const model of [id, base, `Vendor/X/${id}`]) {
      if (getCapabilitiesForModel("commandcode", model).vision !== false) {
        throw new Error(`commandcode denylist entry resolves vision:true for ${model}`);
      }
    }
  }
  if (getCapabilitiesForModel("commandcode", "d1-probe-normal-model").vision !== true) {
    throw new Error("commandcode fallback lost the default-vision behaviour");
  }
}

function capabilitiesSection(privateConstants) {
  return {
    default: deepCopy(DEFAULT_CAPABILITIES),
    models: deepCopy(MODEL_CAPABILITIES),
    providers: deepCopy(PROVIDER_CAPABILITIES),
    patterns: PATTERN_CAPABILITIES.map((entry) => ({ pattern: entry.pattern, caps: deepCopy(entry.caps) })),
    modalityKeys: [...privateConstants.modalityKeys],
    commandcodeTextOnly: [...privateConstants.commandcodeTextOnly],
  };
}

function validateCapabilitiesSection(caps) {
  const expected = ["default", "models", "providers", "patterns", "modalityKeys", "commandcodeTextOnly"];
  for (const key of Object.keys(caps)) {
    if (!expected.includes(key)) throw new Error(`unexpected capabilities section key: ${key}`);
  }
  if (!caps.default || typeof caps.default !== "object" || Array.isArray(caps.default)) {
    throw new Error("capabilities.default must be an object");
  }
  const isCapsTable = (table) => typeof table === "object" && table !== null && !Array.isArray(table);
  for (const [modelId, table] of Object.entries(caps.models)) {
    if (!isCapsTable(table)) throw new Error(`MODEL_CAPABILITIES entry ${modelId} must be an object`);
  }
  for (const [providerId, table] of Object.entries(caps.providers)) {
    if (!isCapsTable(table)) throw new Error(`PROVIDER_CAPABILITIES entry ${providerId} must be an object`);
    for (const [modelId, capsEntry] of Object.entries(table)) {
      if (!isCapsTable(capsEntry)) {
        throw new Error(`PROVIDER_CAPABILITIES[${providerId}][${modelId}] must be an object`);
      }
    }
  }
  for (const [index, entry] of caps.patterns.entries()) {
    if (typeof entry.pattern !== "string" || !isCapsTable(entry.caps)) {
      throw new Error(`PATTERN_CAPABILITIES[${index}] must be {pattern: string, caps: object}`);
    }
  }
  if (!Array.isArray(caps.modalityKeys) || caps.modalityKeys.length === 0) {
    throw new Error("capabilities.modalityKeys must be a nonempty array");
  }
  if (!Array.isArray(caps.commandcodeTextOnly)) {
    throw new Error("capabilities.commandcodeTextOnly must be an array");
  }
  // Every pattern must match a synthetic id built from its own literals, and must reject the
  // one-char near-miss derived from it (the near-miss may match other rules; only this rule's
  // verdict flips). This keeps the differential corpus contract honest against the live matcher.
  for (const { pattern } of caps.patterns) {
    const literals = pattern.split("*").filter((segment) => segment.length > 0);
    if (literals.length === 0) continue;
    const probe = pattern.split("*").join("x");
    if (!matchPattern(pattern, probe)) {
      throw new Error(`synthetic probe id does not match its pattern: ${pattern} vs ${probe}`);
    }
    const target = literals.reduce((longest, segment) => (segment.length > longest.length ? segment : longest));
    const offset = pattern.indexOf(target) + (target.length >> 1);
    const nearMiss = probe.slice(0, offset) + (probe[offset] === "0" ? "1" : "0") + probe.slice(offset + 1);
    if (matchPattern(pattern, nearMiss)) {
      throw new Error(`near-miss still matches its pattern: ${pattern} vs ${nearMiss}`);
    }
  }
  for (const key of Object.keys(caps.default)) {
    if (typeof caps.default[key] === "string" && /https?:\/\//.test(caps.default[key])) {
      throw new Error(`capabilities.default.${key} carries a URL-looking value`);
    }
  }
}

function capabilityCounts(caps) {
  return {
    models: Object.keys(caps.models).length,
    providers: Object.keys(caps.providers).length,
    providerEntries: Object.values(caps.providers).reduce((sum, table) => sum + Object.keys(table).length, 0),
    patterns: caps.patterns.length,
    commandcodeTextOnly: caps.commandcodeTextOnly.length,
  };
}

function thinkingLevelsSection(privateConstants) {
  const cxRegistryModels = getProviderModels("cx").map((entry) => ({
    id: entry.id,
    thinkingLevels: Array.isArray(entry.thinkingLevels) ? [...entry.thinkingLevels] : null,
  }));
  return {
    formatLevels: Object.fromEntries(
      Object.entries(privateConstants.FORMAT_LEVELS).map(([key, levels]) => [key, [...levels]]),
    ),
    baseLevels: [...privateConstants.L.base],
    codexGpt56Levels: [...privateConstants.CODEX_GPT_5_6_LEVELS],
    patternThinking: privateConstants.PATTERN_THINKING.map((entry) => ({
      provider: entry.provider ?? null,
      pattern: entry.pattern,
      levels: [...entry.levels],
    })),
    cxRegistryModels,
    codebuddyLevels: Object.fromEntries(
      Object.keys(CODEBUDDY_STATIC_CAPABILITIES)
        .map((id) => [id, getStaticCodeBuddyThinkingLevels("codebuddy-cn", id)])
        .filter(([, levels]) => levels)
        .map(([id, levels]) => [id, [...levels]]),
    ),
  };
}

function validateThinkingLevelsSection(section) {
  const expected = [
    "formatLevels",
    "baseLevels",
    "codexGpt56Levels",
    "patternThinking",
    "cxRegistryModels",
    "codebuddyLevels",
  ];
  if (Object.keys(section).some((key) => !expected.includes(key))) {
    throw new Error("unexpected thinkingLevelsResolver key");
  }
  const strings = (value, label) => {
    if (!Array.isArray(value) || !value.every((item) => typeof item === "string")) {
      throw new Error(`${label} must be an array of strings`);
    }
  };
  for (const [key, levels] of Object.entries(section.formatLevels)) {
    strings(levels, `formatLevels.${key}`);
  }
  strings(section.baseLevels, "baseLevels");
  for (const [id, levels] of Object.entries(section.codebuddyLevels)) {
    strings(levels, `codebuddyLevels.${id}`);
  }
  strings(section.codexGpt56Levels, "codexGpt56Levels");
  if (!Array.isArray(section.patternThinking)) throw new Error("patternThinking must be an array");
  for (const [index, entry] of section.patternThinking.entries()) {
    const providerOk = entry.provider === null || typeof entry.provider === "string";
    if (!providerOk || typeof entry.pattern !== "string") {
      throw new Error(`patternThinking[${index}] shape`);
    }
    strings(entry.levels, `patternThinking[${index}].levels`);
  }
  if (!Array.isArray(section.cxRegistryModels)) throw new Error("cxRegistryModels must be an array");
  for (const [index, entry] of section.cxRegistryModels.entries()) {
    const levelsOk = entry.thinkingLevels === null || Array.isArray(entry.thinkingLevels);
    if (typeof entry.id !== "string" || !levelsOk) {
      throw new Error(`cxRegistryModels[${index}] shape`);
    }
    if (entry.thinkingLevels !== null) {
      strings(entry.thinkingLevels, `cxRegistryModels[${index}].thinkingLevels`);
    }
  }
}

async function sourceHash(repoRoot) {
  const registryDir = resolve(repoRoot, "open-sse/providers/registry");
  const indexSource = await readFile(resolve(repoRoot, "open-sse/providers/registry/index.js"), "utf8");
  const importedRegistryNames = new Set(
    [...indexSource.matchAll(/from\s+["']\.\/([^"']+\.js)["']/g)].map((match) => match[1]),
  );
  const registryFiles = (await readdir(registryDir, { withFileTypes: true }))
    .filter((entry) => entry.isFile() && entry.name.endsWith(".js"))
    .map((entry) => `open-sse/providers/registry/${entry.name}`)
    .filter(
      (relativePath) =>
        relativePath !== "open-sse/providers/registry/REGISTRY_TEMPLATE.js" ||
        importedRegistryNames.has("REGISTRY_TEMPLATE.js"),
    )
    .sort();
  const sources = [...new Set([...SOURCE_FILES, ...registryFiles])].sort();
  const hash = createHash("sha256");
  hash.update(`generator-version:${GENERATOR_VERSION}\n`);
  for (const relativePath of sources) {
    hash.update(`file:${relativePath}\n`);
    hash.update(await readFile(resolve(repoRoot, relativePath)));
  }
  return { hash: hash.digest("hex"), sources };
}

function validate(value) {
  const seen = new Set();
  const providerIds = new Set();
  const aliasOwners = new Map();
  let modelCount = 0;
  for (const provider of value.providers) {
    if (providerIds.has(provider.id)) throw new Error(`duplicate provider id: ${provider.id}`);
    providerIds.add(provider.id);
    for (const alias of provider.aliases) {
      const existing = aliasOwners.get(alias);
      if (existing && existing !== provider.id) {
        throw new Error(`alias collision: ${alias} maps to ${existing} and ${provider.id}`);
      }
      aliasOwners.set(alias, provider.id);
    }
    for (const model of provider.models) {
      modelCount += 1;
      if (!model.id) throw new Error(`empty model id in ${provider.id}`);
    }
  }
  for (const [alias, providerId] of Object.entries(value.aliases)) {
    if (!providerIds.has(providerId)) throw new Error(`alias ${alias} resolves to missing provider: ${providerId}`);
  }
  const uiIds = new Set();
  for (const ui of value.uiProviders) {
    if (typeof ui.id !== "string" || ui.id.length === 0) {
      throw new Error("uiProviders entry needs a nonempty string id");
    }
    if (uiIds.has(ui.id)) throw new Error(`duplicate ui provider id: ${ui.id}`);
    uiIds.add(ui.id);
    if (ui.alias !== null && typeof ui.alias !== "string") throw new Error(`ui provider ${ui.id} alias type`);
    if (ui.category !== null && typeof ui.category !== "string") throw new Error(`ui provider ${ui.id} category type`);
    if (ui.serviceKinds !== null && !(Array.isArray(ui.serviceKinds) && ui.serviceKinds.every((k) => typeof k === "string"))) {
      throw new Error(`ui provider ${ui.id} serviceKinds must be null or strings`);
    }
    for (const field of ["noAuth", "hasSearchConfig", "hasFetchConfig"]) {
      if (typeof ui[field] !== "boolean") throw new Error(`ui provider ${ui.id} ${field} must be boolean`);
    }
    if (!providerIds.has(ui.id)) throw new Error(`ui provider ${ui.id} is not a registry provider`);
  }
  for (const providerId of Object.keys(value.thinkingLevels)) {
    if (!providerIds.has(providerId)) throw new Error(`thinkingLevels provider ${providerId} is not a registry provider`);
  }
  validateCapabilitiesSection(value.capabilities);
  validatePrivateCapabilityConstants(value.capabilities);
  validateThinkingLevelsSection(value.thinkingLevelsResolver);
  const walk = (node, path = "$") => {
    if (node === null || typeof node !== "object") {
      if (typeof node === "number" && !Number.isFinite(node)) throw new Error(`non-finite JSON value at ${path}`);
      if (
        typeof node === "string" &&
        (path.startsWith("$.uiProviders") ||
          path.startsWith("$.capabilities") ||
          path.startsWith("$.thinkingLevelsResolver"))
      ) {
        if (/https?:\/\//.test(node) || (node.includes(":") && node.includes("//"))) {
          throw new Error(`uiProviders string value looks like a URL at ${path}: ${node}`);
        }
      }
      return;
    }
    if (seen.has(node)) throw new Error(`cyclic value at ${path}`);
    seen.add(node);
    if (Array.isArray(node)) node.forEach((item, index) => walk(item, `${path}[${index}]`));
    else for (const [key, child] of Object.entries(node)) {
      const aliasKey = path === "$.aliases";
      // thinkingLevels keys are registry provider ids; ids like "tokenrouter" are legitimate
      // identifiers covered by the same exemption as $.aliases keys.
      const idKey = path === "$.thinkingLevels";
      if (!aliasKey && !idKey && key !== "noAuth" && key !== "transports" && FORBIDDEN.test(key) && !isTokenLimit(key, child)) {
        throw new Error(`forbidden key at ${path}.${key}`);
      }
      walk(child, `${path}.${key}`);
    }
    seen.delete(node);
  };
  walk(value);
  JSON.stringify(value);
  const thinkingLevelModels = Object.values(value.thinkingLevels).reduce(
    (sum, byModel) => sum + Object.keys(byModel).length,
    0,
  );
  const capabilitiesById = value.providers.reduce(
    (sum, provider) => sum + provider.models.filter((model) => model.capabilitiesById !== undefined).length,
    0,
  );
  const capsCounts = capabilityCounts(value.capabilities);
  const counts = value.counts;
  if (
    counts.uiProviders !== value.uiProviders.length ||
    counts.thinkingLevels !== Object.keys(value.thinkingLevels).length ||
    counts.thinkingLevelModels !== thinkingLevelModels ||
    counts.capabilitiesById !== capabilitiesById ||
    counts.capabilitiesModels !== capsCounts.models ||
    counts.capabilitiesProviders !== capsCounts.providers ||
    counts.capabilitiesProviderEntries !== capsCounts.providerEntries ||
    counts.capabilitiesPatterns !== capsCounts.patterns ||
    counts.capabilitiesCommandcodeTextOnly !== capsCounts.commandcodeTextOnly
  ) {
    throw new Error("artifact counts do not match the new sections");
  }
  return {
    providers: providerIds.size,
    models: modelCount,
    aliases: aliasOwners.size,
    uiProviders: uiIds.size,
    thinkingLevels: Object.keys(value.thinkingLevels).length,
    thinkingLevelModels,
    capabilitiesById,
    capabilities: capsCounts,
  };
}

async function main() {
  const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
  const { stdout } = await execFileAsync("git", ["rev-parse", "HEAD"], { cwd: repoRoot });
  const actualCommit = stdout.trim();
  if (!actualCommit.startsWith(`${FROZEN_COMMIT}`)) {
    throw new Error(`expected frozen commit ${FROZEN_COMMIT}, got ${actualCommit}`);
  }
  const providers = REGISTRY.map(safeProvider);
  const uiProviders = uiProvidersTable();
  const thinkingLevels = thinkingLevelsTable(providers);
  const privateThinking = await loadPrivateThinkingConstants(repoRoot);
  const thinkingLevelsResolver = thinkingLevelsSection(privateThinking);
  const capabilities = capabilitiesSection(await loadPrivateCapabilityConstants(repoRoot));
  const thinkingLevelModels = Object.values(thinkingLevels).reduce(
    (sum, byModel) => sum + Object.keys(byModel).length,
    0,
  );
  const capabilitiesByIdCount = providers.reduce(
    (sum, provider) => sum + provider.models.filter((model) => model.capabilitiesById !== undefined).length,
    0,
  );
  const aliases = Object.fromEntries(
    providers.flatMap((provider) => provider.aliases.map((alias) => [alias, provider.id])),
  );
  const { hash: sourceHashValue, sources } = await sourceHash(repoRoot);
  const capsCounts = capabilityCounts(capabilities);
  const artifact = {
    schemaVersion: 1,
    frozenCommit: actualCommit,
    generatorVersion: GENERATOR_VERSION,
    sourceHash: sourceHashValue,
    hashedSources: sources,
    counts: {
      providers: providers.length,
      models: providers.reduce((sum, item) => sum + item.models.length, 0),
      aliases: Object.keys(aliases).length,
      hashSources: sources.length,
      uiProviders: uiProviders.length,
      thinkingLevels: Object.keys(thinkingLevels).length,
      thinkingLevelModels,
      thinkingResolverFormats: Object.keys(thinkingLevelsResolver.formatLevels).length,
      thinkingResolverPatterns: thinkingLevelsResolver.patternThinking.length,
      thinkingResolverCxModels: thinkingLevelsResolver.cxRegistryModels.length,
      capabilitiesById: capabilitiesByIdCount,
      capabilitiesModels: capsCounts.models,
      capabilitiesProviders: capsCounts.providers,
      capabilitiesProviderEntries: capsCounts.providerEntries,
      capabilitiesPatterns: capsCounts.patterns,
      capabilitiesCommandcodeTextOnly: capsCounts.commandcodeTextOnly,
    },
    omissions: [
      { category: "generated-tts-model-tables", reason: "Dynamic TTS tables are not part of the static LLM catalog." },
      {
        category: "db-backed-capability-sources",
        reason: "setCatalogSource/setCustomCapsSource readers are installed at app startup; stage 3c-2.",
      },
    ],
    aliases,
    providers,
    uiProviders,
    thinkingLevels,
    thinkingLevelsResolver,
    capabilities,
  };
  const summary = validate(artifact);
  const output = `${JSON.stringify(artifact, null, 2)}\n`;
  const destination = outputPath();
  await writeFile(destination, output, "utf8");
  console.error(`generated ${destination}: ${Buffer.byteLength(output)} bytes; ${JSON.stringify(summary)}`);
}

main().catch((error) => {
  console.error(error.stack || error.message);
  process.exitCode = 1;
});
