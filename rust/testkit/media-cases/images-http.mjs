// The image half of rust/testkit/media-http-diff.mjs: a fake ChatGPT and the requests to compare.
// The model name chooses the answer, because a limit locks one model of one account. No login is real.
const PNG = "iVBORw0KGgo=";
const usage = { input_tokens: 20, output_tokens: 300, total_tokens: 320, input_tokens_details: { cached_tokens: 4 } };
const event = (name, data) => `event: ${name}\ndata: ${JSON.stringify(data)}\n\n`;
const stream = [
  event("response.created", {}),
  event("response.image_generation_call.partial_image", { partial_image_b64: "AAAA", partial_image_index: 0 }),
  event("response.output_item.done", { item: { type: "image_generation_call", result: PNG } }),
  event("response.completed", { response: { usage } }),
].join("");

// A model that talks instead of drawing: the client's stream ends in an error, after a 200.
const talk = event("response.output_text.delta", { delta: "I cannot draw that." }) + event("response.completed", { response: {} });

const refusals = {
  "gpt-image-1.5": () => [429, { error: { message: "slow down" } }],
  "gpt-image-2": (login) => login === "Bearer fake-first" && [429, { error: { message: "slow down" } }],
  "gpt-image-2.5-sunburst": () => [400, { error: { message: "the prompt was refused" } }],
  "gpt-image-2.6-sunburst": () => [500, { error: { message: "it broke" } }],
  refused: () => [401, { error: { message: "signed out" } }],
};

/** One request to the fake ChatGPT: what it received, and `[status, type, body]`. */
export function chatgpt(request, text) {
  const body = JSON.parse(text);
  const { authorization } = request.headers;
  const names = ["accept", "chatgpt-account-id", "content-type", "originator", "user-agent", "version"];
  const ids = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;
  const seen = [request.method, request.url, authorization, names.map((name) => request.headers[name]), text.replace(ids, "ID")];
  const refusal = refusals[body.tools?.[0]?.model ?? body.model]?.(authorization);
  if (refusal) return { seen, answer: [refusal[0], "application/json", JSON.stringify(refusal[1])] };
  if (request.url.endsWith("/responses")) return { seen, answer: [200, "text/event-stream", body.model === "talker" ? talk : stream] };
  return { seen, answer: [200, "application/json", JSON.stringify({ created: 1699999999, data: [{ b64_json: PNG }], usage })] };
}

/** Three accounts, the first on the free plan, and the combos. */
export async function setUpImages(store, machine) {
  for (const [index, [name, plan]] of [["free", "free"], ["first", "plus"], ["second", "pro"]].entries()) {
    await store.createProviderConnection({
      provider: "codex", authType: "oauth", name, email: `${name}@example.com`, accessToken: `fake-${name}`, isActive: true, priority: index + 1,
      providerSpecificData: { chatgptAccountId: `account-${name}`, chatgptPlanType: plan },
    });
  }
  await store.createCombo({ name: "pictures", models: ["cx/gpt-image-1.5", "cx/gpt-image-2.6-flare"] });
  await store.createCombo({ name: "turns", models: ["cx/gpt-image-2.5", "cx/gpt-image-2.6-flare"] });
  await store.createCombo({ name: "talkative", models: ["cx/talker-image", "cx/gpt-image-2.6-flare"] });
  await store.createCombo({ name: "hopeless", models: ["cx/gpt-image-1.5", "nobody/x"] });
  await store.updateSettings({ comboStrategies: { turns: { fallbackStrategy: "round-robin" } } });
  const key = await store.createApiKey("pictures-only", machine);
  await store.updateApiKey(key.id, { access: { restricted: true, allow: ["cx/gpt-image-2.5"] } });
  return key.key;
}

export function imageRequests(restricted) {
  const target = "/v1/images/generations";
  const ask = (model, extra) => JSON.stringify({ model, prompt: "một con mèo 漢", ...extra });
  const live = { accept: "text/event-stream" };
  const limited = { authorization: `Bearer ${restricted}` };
  const good = "cx/gpt-image-2.5";
  return [
    ["bad json", "{bad"], ["number body", "5"], ["no model", "{}"], ["no prompt", JSON.stringify({ model: good })], ["empty prompt", ask(good, { prompt: "" })],
    ["ok", ask(good)], ["full id", ask("codex/gpt-image-2.5")], ["edit", ask(good, { image: PNG })], ["image tool", ask(good, { n: 2, size: "1024x1536" })], ["virtual model", ask("cx/gpt-6-sol-image")],
    ["live", ask(good), live], ["live image tool", ask(good, { n: 2 }), live],
    ["binary", ask(good), {}, "?response_format=binary"], ["binary jpeg", ask(good, { output_format: "jpeg" }), {}, "?response_format=binary"], ["other format", ask(good), {}, "?response_format=b64_json"],
    ["chosen by name", ask(good), {}], ["next account", ask("cx/gpt-image-2")], ["next account again", ask("cx/gpt-image-2")],
    ["all limited", ask("cx/gpt-image-1.5")], ["still limited", ask("cx/gpt-image-1.5")], ["prompt refused", ask("cx/gpt-image-2.5-sunburst")], ["broken", ask("cx/gpt-image-2.6-sunburst")],
    ["not an image provider", ask("claude/claude-sonnet-4-5")], ["no provider", ask("nobody/x")],
    ["combo", ask("pictures")], ["combo binary", ask("pictures"), {}, "?response_format=binary"],
    ["combo turn 1", ask("turns")], ["combo turn 2", ask("turns")], ["combo turn 3", ask("turns")], ["combo live", ask("turns"), live], ["combo live after talk", ask("talkative"), live], ["combo hopeless", ask("hopeless")],
    ["key allowed", ask(good), limited], ["key denied", ask("cx/gpt-image-2"), limited], ["key denied combo", ask("pictures"), limited],
    ["signed out", ask("cx/refused-image")],
  ].map(([name, body, headers = {}, query = ""]) => [`image: ${name}`, body, headers, target + query]);
}
