// Writes the media settings (embeddings, speech, transcription, images) of every provider as JSON
// for rust/nr-media. The registry is imported, never parsed, so the port reads what Node reads.
// Usage: cd rust/testkit && node --import ./d1-loader-register.mjs ../tools/generate-media-data.mjs [out.json]
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Nothing here may reach the network.
globalThis.fetch = () => Promise.reject(new Error("offline"));

const { PROVIDER_MEDIA } = await import("../../open-sse/providers/index.js");
const { PROVIDER_MODELS, PROVIDER_ID_TO_ALIAS } = await import("../../open-sse/config/providerModels.js");
const { AI_PROVIDERS } = await import("../../src/shared/constants/providers.js");

const CONFIGS = ["embeddingConfig", "ttsConfig", "sttConfig", "imageConfig"];
const KINDS = new Set(["embedding", "tts", "stt", "image"]);

// JSON drops a function or an undefined value without a word: stop instead.
function assertPlain(value, where) {
  if (value === null || ["string", "boolean"].includes(typeof value)) return;
  if (typeof value === "number" && Number.isFinite(value)) return;
  if (Array.isArray(value)) {
    value.forEach((item, index) => assertPlain(item, `${where}[${index}]`));
    return;
  }
  if (typeof value === "object" && Object.getPrototypeOf(value) === Object.prototype) {
    for (const [key, item] of Object.entries(value)) assertPlain(item, `${where}.${key}`);
    return;
  }
  throw new Error(`${where} is not plain JSON data (${typeof value})`);
}

const pick = (source) =>
  Object.fromEntries(CONFIGS.filter((key) => source?.[key]).map((key) => [key, source[key]]));

const kindOf = (model) => model?.kind || model?.type || "llm";
const mediaModels = (key) => (PROVIDER_MODELS[key] || []).filter((model) => KINDS.has(kindOf(model)));

const ids = [...new Set([...Object.keys(PROVIDER_MEDIA), ...Object.keys(AI_PROVIDERS)])].sort();
const providers = {};
for (const id of ids) {
  const app = AI_PROVIDERS[id];
  const alias = PROVIDER_ID_TO_ALIAS[id] || id;
  const entry = {
    alias,
    appAlias: app?.alias ?? null,
    serviceKinds: app?.serviceKinds ?? [],
    noAuth: Boolean(app?.noAuth),
    config: pick(PROVIDER_MEDIA[id]),
    // `PROVIDER_MODELS` is read by alias in one place and by id in another.
    modelsByAlias: mediaModels(alias),
    modelsById: mediaModels(id),
  };
  // `open-sse` reads PROVIDER_MEDIA and `src/sse/handlers` reads AI_PROVIDERS. One copy is enough
  // only while both say the same.
  if (JSON.stringify(entry.config) !== JSON.stringify(pick(app))) {
    throw new Error(`${id}: PROVIDER_MEDIA and AI_PROVIDERS differ, the port needs both`);
  }
  const used = Object.keys(entry.config).length
    || entry.modelsByAlias.length || entry.modelsById.length
    || entry.serviceKinds.some((kind) => KINDS.has(kind));
  if (!used) continue;
  assertPlain(entry, id);
  providers[id] = entry;
}

const count = (key) => Object.values(providers).filter((entry) => entry.config[key]).length;

const out = process.argv[2]
  ? path.resolve(process.argv[2])
  : fileURLToPath(new URL("../nr-media/data/media.json", import.meta.url));
mkdirSync(path.dirname(out), { recursive: true });
writeFileSync(out, `${JSON.stringify({ geminiTtsModels: PROVIDER_MODELS["gemini-tts-models"] || [], providers }, null, 1)}\n`);

console.log(`${Object.keys(providers).length} providers | ${CONFIGS.map((key) => `${key} ${count(key)}`).join(" | ")}`);
