// The router cases of media-diff.mjs: a System One model picks the member of a smart combo.
// Every key is fake.
const JSON_TYPE = { "content-type": "application/json" };
const answer = (body, status = 200) => ({ status, headers: JSON_TYPE, body: typeof body === "string" ? body : JSON.stringify(body) });
const route = (extra = {}) => ({ answers: { route: { type: "choice", choice: "b/2", confidence: 0.9, probabilities: { "a/1": 0.1, "b/2": 0.9 }, ...extra } } });
const user = (content) => ({ messages: [{ role: "user", content }] });

export function routerCases() {
  const cases = [];
  const add = (id, extra = {}) => cases.push({
    id: `router-${id}`, kind: "router", provider: "opencode", model: "jev-1.13-free", models: ["a/1", "b/2"],
    body: user("hello"), credentials: { accessToken: "public" }, upstream: [answer(route())], ...extra,
  });
  const key = { apiKey: "fake-key" };
  const at = (baseUrl, more = {}) => ({ ...key, providerSpecificData: { baseUrl, ...more } });

  // ---- every provider that has such models
  add("opencode");
  for (const [provider, model] of [["opencode-zen", "jev-1.13"], ["opencode-go", "jev-1.14"], ["openrouter", "typesafe/jev-1.13"], ["ollama", "clef"], ["ollama-local", "clef"], ["nace", "drex"], ["v1m", "jev"]]) {
    add(provider, { provider, model, credentials: key });
    add(`${provider}-own-address`, { provider, model, credentials: at(" http://10.0.0.5:9/ ") });
  }
  for (const [id, base] of [["v1", "http://h/v1"], ["v1-slash", "http://h/v1//"], ["whole", "http://h/v1/systemone"], ["other", "http://h/api"], ["blank", "  "]]) {
    add(`address-${id}`, { provider: "nace", model: "drex", credentials: at(base) });
  }
  const cloudflare = { provider: "cloudflare-ai", model: "@cf/cloudflare/clef", credentials: { ...key, providerSpecificData: { accountId: "acc" } } };
  add("cloudflare", { ...cloudflare, upstream: [answer({ result: route(), success: true })] });
  add("cloudflare-no-account", { ...cloudflare, credentials: key, upstream: [] });
  add("cloudflare-fields", { ...cloudflare, model: "@cf/cloudflare/clairic", upstream: [] });
  add("unknown-provider", { provider: "openai", model: "x", credentials: key, upstream: [] });
  add("no-token", { provider: "nace", model: "drex", credentials: {} });
  add("login-token", { provider: "nace", model: "drex", credentials: { accessToken: "fake-login" } });

  // ---- what the router reads
  const parts = (...texts) => texts.map((text) => ({ type: "text", text }));
  const bodies = {
    "last-user": { messages: [...user("first").messages, { role: "assistant", content: "ok" }, ...user("second").messages, { role: "assistant", content: "last" }] },
    parts: user([...parts("one", "two"), { type: "image_url", image_url: { url: "x" } }, "three"]),
    "blank-user": { messages: [{ role: "user", content: "before" }, { role: "user", content: "  " }] },
    "tool-result-only": { messages: [{ role: "user", content: "ask" }, { role: "user", content: [{ type: "tool_result", content: "out" }] }] },
    "no-user": { messages: [{ role: "system", content: "rules" }, { role: "assistant", content: " only me " }] },
    responses: { input: [{ type: "message", role: "user", content: [{ type: "input_text", text: "x" }] }, { type: "message", role: "user", content: "codex" }] },
    "text-input": { input: " plain " }, prompt: { prompt: "legacy" },
    long: user("x".repeat(2500)), emoji: user("😀 é 漢"), "emoji-at-cut": user(`${"x".repeat(1999)}😀`),
  };
  for (const [id, body] of Object.entries(bodies)) add(`reads-${id}`, { body });
  for (const [id, body] of Object.entries({ nothing: {}, blank: user(" "), "no-messages": { messages: [] } })) add(`empty-${id}`, { body, upstream: [] });
  add("one-model", { models: ["a/1"], upstream: [] });
  add("odd-names", { models: [" a/1 ", "b/2", "b/2"] });

  // ---- what it answers
  const answers = {
    unsure: route({ confidence: null }), "text-confidence": route({ confidence: "0.9" }), "no-probabilities": route({ probabilities: null }), "list-probabilities": route({ probabilities: [1] }),
    "text-probabilities": route({ probabilities: { "a/1": "0.25", "b/2": "x", c: null } }), padded: route({ choice: " b/2 " }), "no-choice": route({ choice: "" }), "number-choice": route({ choice: 5 }),
    "no-route": { answers: {} }, null: "null", list: "[]", html: "<html>", empty: "", wrapped: { result: route() }, "wrapped-and-plain": { ...route({ choice: "a/1" }), result: route() },
  };
  for (const [id, body] of Object.entries(answers)) add(`answers-${id}`, { upstream: [answer(body)] });
  for (const status of [400, 401, 403, 429, 500, 503]) add(`status-${status}`, { upstream: [answer({ error: { message: "no" } }, status)] });
  add("unreachable", { upstream: [{ throw: "TypeError", message: "fetch failed" }] });
  return cases;
}
