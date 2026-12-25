// Image cases of rust/testkit/media-diff.mjs. Codex: the native Images API (generate and edit), the
// image tool behind the Responses API, the retry on another main model, the client's stream and the
// raw image output. Every login is made up here.
const base = "https://pictures.example";
const PNG = "iVBORw0KGgo=";
const b64url = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
const token = (claims) => ["e30", b64url({ "https://api.openai.com/auth": claims }), "signature"].join(".");

const json = (body, status = 200) => ({ status, headers: { "content-type": "application/json" }, body: typeof body === "string" ? body : JSON.stringify(body) });
const event = (name, data) => `event: ${name}\ndata: ${typeof data === "string" ? data : JSON.stringify(data)}\n\n`;
const sse = (...texts) => ({ status: 200, headers: { "content-type": "text/event-stream" }, chunks: texts.map((text) => (typeof text === "string" ? { text } : text)) });

const usage = { input_tokens: 20, output_tokens: 300, total_tokens: 320, input_tokens_details: { cached_tokens: 4 }, output_tokens_details: { reasoning_tokens: 7 } };
const native = json({ created: 1699999999, data: [{ b64_json: PNG }], usage });
const imageItem = { type: "image_generation_call", id: "ig_1", status: "completed", result: PNG };
const itemDone = event("response.output_item.done", { item: imageItem });
const completed = (response = { usage }) => event("response.completed", { response });
const drawn = [
  event("response.created", { response: { id: "resp_1" } }),
  event("response.image_generation_call.in_progress", {}),
  event("response.image_generation_call.generating", {}),
  event("response.image_generation_call.partial_image", { partial_image_b64: "AAAA", partial_image_index: 0 }),
  itemDone,
  completed(),
];

export function imageCases() {
  const cases = [];
  const add = (id, body, upstream, extra = {}) => {
    const { model = "gpt-image-2.5", provider = "codex", credentials = {}, stream = false, binary = false } = extra;
    cases.push({
      id: `images-codex-${id}`, kind: "images", provider, model, body: { model: `${provider}/${model}`, prompt: "a cat", ...body },
      credentials: { accessToken: "fake-at", connectionId: "conn", providerSpecificData: { chatgptAccountId: "acct-1" }, ...credentials },
      streamToClient: stream, binaryOutput: binary, upstream,
    });
  };
  const tool = { n: 2 };

  // What goes to the native endpoint and what to the image tool.
  add("native", {}, [native]);
  for (const model of ["gpt-image-1.5", "gpt-image-2", "gpt-image-2.5-flare", "gpt-image-2.5-sunburst", "gpt-image-2.6-flare", "gpt-image-2.6-sunburst"]) add(`native-${model}`, {}, [native], { model });
  for (const model of ["gpt-6-sol-image", "gpt-5.6-terra-image", "gpt-6-sol", "-image", "gpt-image-3"]) add(`virtual-${model}`, {}, [sse(...drawn)], { model });
  const nativeControls = {
    "n-1": { n: 1 }, "n-null": { n: null }, "size-auto": { size: "auto" }, "size-empty": { size: "" }, "png": { output_format: "PNG" }, "format-empty": { output_format: "" },
    "background-auto": { background: "auto" }, "background-opaque": { background: "opaque" }, "quality-high": { quality: "high" }, "quality-low": { quality: "low" }, "compression-null": { output_compression: null },
  };
  for (const [name, body] of Object.entries(nativeControls)) add(`native-${name}`, body, [native]);
  const toolControls = {
    "n-2": { n: 2 }, "n-text": { n: "1" }, "n-zero": { n: 0 }, "size": { size: "1024x1536" }, "webp": { output_format: "WebP" }, "transparent": { background: "transparent" },
    "quality-hd": { quality: "hd" }, "compression": { output_compression: 80 }, "compression-zero": { output_compression: 0 },
    "all": { n: 1, size: "1536x1024", quality: "medium", background: "auto", output_format: "jpeg", image_detail: "low" },
  };
  for (const [name, body] of Object.entries(toolControls)) add(`tool-${name}`, body, [sse(...drawn)]);
  add("format-number", { output_format: 5 }, []);
  add("format-list", { output_format: ["png"] }, []);

  // Reference images.
  const refs = {
    data: { image: `data:image/jpeg;base64,${PNG}` }, "data-capital": { image: `DATA:IMAGE/jpeg;base64,${PNG}` }, link: { image: `${base}/a.png` }, bare: { image: PNG },
    list: { images: [`${base}/1.png`, PNG, "", null, 5, { url: "x" }] }, both: { images: [`${base}/1.png`], image: `${base}/2.png` }, "empty-list": { images: [] }, object: { image: { url: `${base}/a.png` } }, "images-text": { images: "abc" },
  };
  for (const [name, body] of Object.entries(refs)) {
    add(`ref-${name}`, body, [native]);
    add(`tool-ref-${name}`, { ...body, ...tool }, [sse(...drawn)]);
  }
  add("tool-ref-detail", { image: PNG, image_detail: "auto", ...tool }, [sse(...drawn)]);
  add("virtual-ref", { image: PNG }, [sse(...drawn)], { model: "gpt-6-sol-image" });

  // The request itself.
  add("no-prompt", { prompt: "" }, []);
  add("prompt-list", { prompt: ["a", "b"] }, [native]);
  add("prompt-unicode", { prompt: "một con mèo 漢 \u2028 \"q\"" }, [native]);
  add("no-provider", {}, [], { provider: "nobody" });
  const logins = {
    "no-token": { accessToken: null }, "account-from-token": { providerSpecificData: {}, idToken: token({ chatgpt_account_id: "acct-from-token" }) },
    "account-stored-first": { idToken: token({ chatgpt_account_id: "acct-from-token" }) }, "bad-token": { providerSpecificData: {}, idToken: "a.b.c" }, "two-part-token": { providerSpecificData: null, idToken: "a.b" },
    "no-account": { providerSpecificData: null }, "claims-missing": { providerSpecificData: {}, idToken: ["e30", b64url({}), "s"].join(".") },
  };
  for (const [name, credentials] of Object.entries(logins)) add(`login-${name}`, {}, [native], { credentials });

  // Answers of the native endpoint.
  const nativeAnswers = {
    "no-created": { data: [{ b64_json: PNG }] }, "created-zero": { created: 0, data: [{ b64_json: PNG }] }, "url": { created: 5, data: [{ url: `${base}/out.png` }] }, "two": { created: 5, data: [{}, { b64_json: PNG }] },
    "empty": { created: 5, data: [] }, "no-data": {}, "null": null, "data-object": { data: {} }, "null-item": { created: 5, data: [null, { b64_json: PNG }] },
    "error": { error: { message: "refused", code: "moderation", type: "invalid", param: "prompt" } }, "error-empty": { error: { message: "" } }, "extra": { created: 5, data: [{ b64_json: PNG, revised_prompt: "x" }], other: 1 },
  };
  for (const [name, body] of Object.entries(nativeAnswers)) {
    add(`answer-${name}`, {}, [json(body)]);
    add(`answer-stream-${name}`, {}, [json(body)], { stream: true });
  }
  add("answer-not-json", {}, [json("<html>")]);
  add("answer-body-breaks", {}, [{ status: 200, headers: {}, chunks: [{ text: "{" }, { error: "connection lost" }] }]);

  // Usage: only whole, non-negative counts are reported.
  const counts = {
    openai: { prompt_tokens: 3, completion_tokens: 4 }, zero: { input_tokens: 0, output_tokens: 0, total_tokens: 0 }, "no-output": { input_tokens: 3 }, negative: { input_tokens: -1, output_tokens: 2 },
    fraction: { input_tokens: 1.5, output_tokens: 2 }, text: { input_tokens: "3", output_tokens: 4 }, list: [3, 4], "total-text": { input_tokens: 3, output_tokens: 4, total_tokens: "7" }, "total-differs": { input_tokens: 3, output_tokens: 4, total_tokens: 99 },
    "null-input": { input_tokens: null, prompt_tokens: 3, output_tokens: 4 }, cached: { prompt_tokens: 3, completion_tokens: 4, prompt_tokens_details: { cached_tokens: 0 }, completion_tokens_details: { reasoning_tokens: 0 } },
    "cached-negative": { input_tokens: 3, output_tokens: 4, input_tokens_details: { cached_tokens: -1 }, output_tokens_details: { reasoning_tokens: 1.5 } }, "total-negative": { input_tokens: 3, output_tokens: 4, total_tokens: -7 }, huge: { input_tokens: 9007199254740992, output_tokens: 1 },
  };
  for (const [name, raw] of Object.entries(counts)) {
    add(`usage-${name}`, {}, [json({ created: 5, data: [{ b64_json: PNG }], usage: raw })]);
    add(`usage-binary-${name}`, {}, [json({ created: 5, data: [{ b64_json: PNG }], usage: raw })], { binary: true });
    add(`usage-tool-${name}`, tool, [sse(itemDone, completed({ usage: raw }))]);
  }

  // The event stream of the image tool, collected and passed on to the client.
  const failure = { message: "no luck", code: "server_error", type: "server", param: null };
  const streams = {
    whole: drawn,
    "one-chunk": [drawn.join("")],
    "cut-anywhere": drawn.join("").match(/[\s\S]{1,17}/g),
    "cut-in-a-character": [{ b64: Buffer.from(event("response.output_text.delta", { delta: "mèo" })).subarray(0, 56).toString("base64") }, { b64: Buffer.from(event("response.output_text.delta", { delta: "mèo" })).subarray(56).toString("base64") }],
    "crlf": [itemDone.replaceAll("\n", "\r\n"), completed()],
    "no-last-blank-line": [itemDone.trimEnd()],
    "no-event-name": [`data: ${JSON.stringify({ item: imageItem })}\n\n`],
    "split-data": [`event: response.output_item.done\ndata: {"item":\ndata: ${JSON.stringify(imageItem)}}\n\n`],
    comments: [`: ping\n\n${itemDone}`],
    "completed-output": [event("response.completed", { response: { output: [{ type: "message" }, null, imageItem], usage } })],
    "done-top-level": [event("response.done", { output: [imageItem], usage })],
    "last-image-wins": [itemDone, event("response.output_item.done", { item: { ...imageItem, result: "BBBB" } })],
    "empty": [], "nothing": [completed()],
    "text-delta": [event("response.output_text.delta", { delta: "I can" }), event("response.output_text.delta", { delta: "not." }), completed()],
    "text-message": [event("response.output_item.done", { item: { type: "message", content: ["a", { text: "b" }, { output_text: "c" }, null, {}] } })],
    "text-message-empty": [event("response.output_text.delta", { delta: "kept" }), event("response.output_item.done", { item: { type: "message", content: [] } })],
    "text-long": [event("response.output_text.delta", { delta: `  ${"é😀".repeat(200)}` })],
    "text-blank": [event("response.output_text.delta", { delta: "   " })],
    "item-error": [event("response.output_item.done", { item: { type: "image_generation_call", error: { message: "blocked" } } })],
    "item-error-text": [event("response.output_item.done", { item: { type: "image_generation_call", error: "blocked" } })],
    "item-message": [event("response.output_item.done", { item: { type: "image_generation_call", message: "blocked" } })],
    "item-no-reason": [event("response.output_item.done", { item: { type: "image_generation_call" } })],
    "error-event": [drawn[0], event("error", { error: failure }), itemDone],
    "error-flat": [event("error", failure)],
    "failed": [event("response.failed", { response: { error: failure } })],
    "failed-empty": [event("response.failed", {})],
    "error-bad-json": [event("error", "{bad")],
    "error-no-data": ["event: error\n\n", itemDone],
    "bad-json": [event("response.output_item.done", "{bad"), event("response.completed", "{bad"), event("response.output_text.delta", "{bad"), event("response.image_generation_call.partial_image", "{bad"), itemDone],
    "null-data": [event("response.output_item.done", "null"), event("response.completed", "null"), event("response.output_text.delta", "null"), itemDone],
    "partial-empty": [event("response.image_generation_call.partial_image", {}), event("response.image_generation_call.partial_image", { partial_image_b64: "CCCC" }), itemDone],
    "connection-lost": [drawn[0], { error: "connection lost" }],
    "many-events": [...Array.from({ length: 9 }, (_, i) => event(`response.step.${i}`, {})), itemDone],
  };
  for (const [name, chunks] of Object.entries(streams)) {
    add(`stream-collected-${name}`, tool, [sse(...chunks)]);
    add(`stream-client-${name}`, tool, [sse(...chunks)], { stream: true });
  }

  // Refusals, and the one retry on another main model.
  const unsupported = json({ detail: "The 'gpt-6-sol' model is not supported when using Codex with a ChatGPT account." }, 400);
  add("fallback", tool, [unsupported, sse(...drawn)]);
  add("fallback-stream", tool, [unsupported, sse(...drawn)], { stream: true });
  add("fallback-refused", tool, [unsupported, json({ error: { message: "still no" } }, 429)]);
  add("fallback-unreachable", tool, [unsupported, { throw: "TypeError", message: "fetch failed" }]);
  add("fallback-not-for-native", {}, [unsupported]);
  add("fallback-not-for-virtual", {}, [unsupported], { model: "gpt-6-sol-image" });
  add("fallback-other-text", tool, [json({ detail: "bad size" }, 400)]);
  add("fallback-other-status", tool, [{ ...unsupported, status: 422 }]);
  for (const status of [401, 403, 404, 429, 500, 503]) add(`refused-${status}`, {}, [json({ error: { message: `status ${status}` } }, status)]);
  add("refused-text", {}, [json("plain", 502)]);
  add("refused-empty", {}, [json("", 429)]);
  add("unreachable", {}, [{ throw: "TypeError", message: "fetch failed", cause: { code: "ECONNREFUSED", message: "connect ECONNREFUSED" } }]);

  // The raw image instead of JSON.
  const picture = { status: 200, headers: { "content-type": "image/png" }, body: "picture bytes" };
  add("binary", {}, [native], { binary: true });
  add("binary-tool", { output_format: "JPEG", ...tool }, [sse(...drawn)], { binary: true });
  for (const output_format of ["webp", "jpg", "jpeg", "gif"]) add(`binary-${output_format}`, { output_format, ...tool }, [sse(...drawn)], { binary: true });
  add("binary-link", {}, [json({ created: 5, data: [{ url: `${base}/out.png` }] }), picture], { binary: true });
  add("binary-link-refused", {}, [json({ created: 5, data: [{ url: `${base}/out.png` }] }), json("gone", 404)], { binary: true });
  add("binary-link-unreachable", {}, [json({ created: 5, data: [{ url: `${base}/out.png` }] }), { throw: "TypeError", message: "fetch failed" }], { binary: true });
  add("binary-second-item", {}, [json({ created: 5, data: [{}, { b64_json: PNG }] })], { binary: true });
  add("binary-odd-base64", {}, [json({ created: 5, data: [{ b64_json: " iVBO_w0K-Ggo=\n!!" }] })], { binary: true });
  add("binary-stream", tool, [sse(...drawn)], { binary: true, stream: true });
  return cases;
}
