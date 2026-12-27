// Writes what `GET /v1/models/info` reads (src/app/api/v1/models/info/route.js) as JSON for
// rust/nr-media, and the voices that `GET /v1/models/tts` lists for rust/nr-catalog. The registry is imported, never parsed, so the port reads what Node reads.
// Usage: cd rust/testkit && node --import ./d1-loader-register.mjs ../tools/generate-model-info.mjs
import { readFileSync, writeFileSync } from "node:fs";

// Nothing here may reach the network.
globalThis.fetch = () => Promise.reject(new Error("offline"));

const { PROVIDER_MODELS } = await import("../../open-sse/config/providerModels.js");
const { AI_PROVIDERS, ALIAS_TO_ID } = await import("../../src/shared/constants/providers.js");
const { getModelKind } = await import("../../src/shared/constants/models.js");

// Only what the route shows: everything else in the registry stays out of the file.
const SHOWN = ["params", "capabilities", "options", "dimensions", "contextWindow"];
const pick = (source, keys) => Object.fromEntries(keys.filter((key) => source[key]).map((key) => [key, source[key]]));

const models = {};
for (const [key, list] of Object.entries(PROVIDER_MODELS)) {
  models[key] = list.map((model) => ({
    id: model.id, name: model.name || model.id, kind: getModelKind(model, "llm"), ...pick(model, SHOWN),
  }));
}
const web = {};
for (const [id, provider] of Object.entries(AI_PROVIDERS)) {
  const { searchConfig, fetchConfig } = provider;
  if (!searchConfig && !fetchConfig) continue;
  web[id] = {
    name: provider.name,
    ...(searchConfig && { search: pick(searchConfig, ["searchTypes", "maxMaxResults", "requiredOptions"]) }),
    ...(fetchConfig && { fetch: true }),
  };
}
const write = (file, data) => writeFileSync(new URL(file, import.meta.url), `${JSON.stringify(data)}\n`);
write("../nr-media/data/model-info.json", { aliases: ALIAS_TO_ID, web, models });

// `/v1/search` and `/v1/web/fetch` (rust/nr-media/src/web.rs). Every provider is named, so an unknown
// one can be told from one that cannot search.
const { ANTIGRAVITY_IDE_USER_AGENT } = await import("../../open-sse/providers/shared.js");
const WEB = ["noAuth", "credentialFallback", "searchConfig", "fetchConfig", "searchViaChat"];
const providers = Object.fromEntries(Object.entries(AI_PROVIDERS).map(([id, provider]) => [id, pick(provider, WEB)]));
for (const [id, { searchConfig, searchViaChat }] of Object.entries(providers)) {
  if (searchConfig && searchViaChat) throw new Error(`${id}: the port has no failover from a search service to a chat`);
}
write("../nr-media/data/web.json", { antigravityUserAgent: ANTIGRAVITY_IDE_USER_AGENT, providers });

// open-sse/config/ttsModels.js adds lists that the provider registry, and so the catalog, lacks.
const catalog = JSON.parse(readFileSync(new URL("../nr-catalog/data/provider_registry.normalized.json", import.meta.url), "utf8"));
const listed = new Set(catalog.providers.filter(({ models: list }) => list.length).map(({ id }) => id));
const voices = {};
for (const [key, list] of Object.entries(models)) {
  if (!AI_PROVIDERS[key] || listed.has(key) || !list.length) continue;
  if (list.some(({ kind }) => kind !== "tts")) throw new Error(`${key}: a list missing in the catalog is not only voices`);
  voices[key] = list.map(({ id }) => id);
}
write("../nr-catalog/data/tts-voices.json", voices);
console.log(`${Object.keys(models).length} lists, ${Object.keys(web).length} web providers, voices of ${Object.keys(voices).join(", ")}`);
