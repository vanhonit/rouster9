// The questions and the database of rust/testkit/skills-http-diff.mjs.

// These ask their provider for a live list, or pool deployments (azure, refused by the port).
const NOT_STATIC = new Set(["minimax", "opencode", "kiro", "qoder", "qoder-cn", "kimchi", "github", "clinepass", "cline", "grok-cli", "cursor", "zed", "commandcode", "azure"]);

/** Every model under its list's name, every provider's `search` and `fetch`, and the refusals. */
export function infoQueries({ AI_PROVIDERS, ALIAS_TO_ID, PROVIDER_MODELS }) {
  const ids = new Set();
  const kinds = new Set();
  for (const [key, list] of Object.entries(PROVIDER_MODELS)) {
    for (const model of list) {
      ids.add(`${key}/${model.id}`);
      if (model.kind || model.type) kinds.add([`${key}/${model.id}`, model.kind || model.type].join("\n"));
    }
  }
  // An alias of the page and the provider's id reach the same list.
  for (const [alias, id] of Object.entries(ALIAS_TO_ID)) {
    const [first] = PROVIDER_MODELS[alias] || PROVIDER_MODELS[id] || [];
    if (first) ids.add(`${alias}/${first.id}`).add(`${id}/${first.id}`);
  }
  for (const [id, { alias }] of Object.entries(AI_PROVIDERS)) for (const name of ["search", "fetch"]) ids.add(`${id}/${name}`).add(`${alias}/${name}`);
  const ask = (id, kind) => `?id=${encodeURIComponent(id)}${kind === undefined ? "" : `&kind=${kind}`}`;
  return [
    "", "?id=", ask("no-slash"), ask("nobody/x"), ask("/x"), ask("openai/"), ask("openai/gpt-4o", "tts"), ask("openai/gpt-4o", ""),
    ...[...ids].map((id) => ask(id)), ...[...kinds].map((pair) => ask(...pair.split("\n"))),
  ];
}

/** An account for every provider with a fixed list, plus combos, own models, names and a limited key. */
export async function connectEverything(store, AI_PROVIDERS, PROVIDER_MODELS) {
  await store.updateProviderConnection((await store.getProviderConnections({ provider: "opencode" }))[0].id, { isActive: true });
  for (const id of Object.keys(AI_PROVIDERS)) {
    if (NOT_STATIC.has(id)) continue;
    await store.createProviderConnection({ provider: id, authType: "apikey", name: id, apiKey: `fake-${id}`, isActive: true });
  }
  await store.createCombo({ name: "team", models: ["cx/gpt-5.5", "oc/big-pickle"] });
  await store.createCombo({ name: "my combo", models: ["cx/gpt-5.5"] });
  await store.createCombo({ name: "find", kind: "webSearch", models: ["tavily/search"] });
  await store.createCombo({ name: "read", kind: "webFetch", models: ["exa/fetch"] });
  for (const type of ["image", "tts", "stt", "embedding", "imageToText", "llm"]) await store.addCustomModel({ providerAlias: "openai", id: `own-${type}`, type, name: type });
  await store.setModelAlias("drawing", "openai/some-image-model");
  await store.setModelAlias("speaking", "openai/some-tts-model");
  const image = PROVIDER_MODELS.cx.find((model) => (model.kind || model.type) === "image");
  await store.disableModels("cx", [image.id]);
  const key = await store.createApiKey("limited", "skills-http-diff");
  await store.updateApiKey(key.id, { access: { restricted: true, allow: ["cx/gpt-5.5", "cx/gpt-image-2", "find"] } });
  return key.key;
}
