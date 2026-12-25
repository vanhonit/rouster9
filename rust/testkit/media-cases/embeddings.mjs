// The embeddings cases of media-diff.mjs. Every key is fake.
import { readFileSync } from "node:fs";

const media = JSON.parse(readFileSync(new URL("../../nr-media/data/media.json", import.meta.url), "utf8"));
const JSON_TYPE = { "content-type": "application/json" };
const answer = (body, status = 200) => ({ status, headers: JSON_TYPE, body: JSON.stringify(body) });
const raw = (body, status, type = "text/html") => ({ status, headers: { "content-type": type }, body });
const vector = (index, values = [0.1, -0.25, 1e-7]) => ({ object: "embedding", index, embedding: values });
const list = (count = 1, extra = {}) => ({
  object: "list",
  data: Array.from({ length: count }, (_, index) => vector(index)),
  model: "upstream-model",
  usage: { prompt_tokens: 5, total_tokens: 5 },
  ...extra,
});

// The ids `embeddingProviders/index.js` serves through its OpenAI-compatible adapter.
const OPENAI_COMPATIBLE = [
  "openai", "openrouter", "mistral", "voyage-ai", "fireworks",
  "together", "nebius", "nvidia", "jina-ai", "vercel-ai-gateway",
];

export function embeddingCases() {
  const cases = [];
  const add = (id, provider, body, upstream, extra = {}) => {
    const { model = "embed-1", credentials = {} } = extra;
    cases.push({
      id: `embeddings-${id}`,
      kind: "embeddings",
      provider,
      model,
      body: { model: `${provider}/${model}`, ...body },
      credentials: { apiKey: "fake-key", connectionId: "conn-1", connectionName: "test", ...credentials },
      upstream,
    });
  };
  const ok = [answer(list())];

  for (const provider of OPENAI_COMPATIBLE) {
    add(`${provider}-text`, provider, { input: "hello" }, ok);
    add(`${provider}-many`, provider, { input: ["a", "b"], dimensions: 256, encoding_format: "base64" }, [answer(list(2))]);
    add(`${provider}-token`, provider, { input: "hello" }, ok, { credentials: { apiKey: null, accessToken: "fake-access" } });
  }

  // `input_type` is sent only for a model whose registry entry declares it.
  for (const [provider, entry] of Object.entries(media.providers)) {
    if (!OPENAI_COMPATIBLE.includes(provider)) continue;
    for (const model of entry.modelsByAlias.filter((item) => (item.kind || item.type) === "embedding")) {
      const name = model.id.replaceAll("/", "_");
      add(`model-${provider}-${name}`, provider, { input: "hello" }, ok, { model: model.id });
      if (!model.params) continue;
      for (const [label, value] of [["query", "query"], ["passage", "passage"], ["unknown", "other"], ["empty", ""], ["null", null], ["number", 5]]) {
        add(`type-${provider}-${name}-${label}`, provider, { input: "hello", input_type: value }, ok, { model: model.id });
      }
    }
  }
  add("type-undeclared", "openai", { input: "hello", input_type: "query" }, ok);

  // `Number(dimensions)` of JavaScript.
  for (const [label, value] of [
    ["text", "256"], ["spaces", " 256 "], ["hex", "0x10"], ["fraction", 1.5], ["exponent", "1e2"], ["zero", 0],
    ["negative", -1], ["blank", ""], ["word", "abc"], ["null", null], ["true", true], ["list", [64]], ["object", {}],
  ]) {
    add(`dimensions-openai-${label}`, "openai", { input: "hello", dimensions: value }, ok);
    add(`dimensions-gemini-${label}`, "gemini", { input: "hello", dimensions: value }, [answer({ embedding: { values: [0.5] } })]);
    add(`dimensions-ollama-${label}`, "ollama-local", { input: "hello", dimensions: value }, ok);
  }
  for (const [label, value] of [["empty", ""], ["null", null], ["number", 1]]) {
    add(`encoding-${label}`, "openai", { input: "hello", encoding_format: value }, ok);
  }

  // The input itself.
  for (const [label, value] of [["empty", ""], ["zero", 0], ["null", null], ["number", 5], ["object", { a: 1 }], ["true", true]]) {
    add(`input-${label}`, "openai", { input: value }, []);
  }
  add("input-missing", "openai", {}, []);
  add("input-empty-list", "openai", { input: [] }, ok);
  add("input-tokens", "openai", { input: [[1, 2, 3], [4]] }, [answer(list(2))]);
  add("input-unicode", "openai", { input: "xin chào 😀 \u2028" }, ok);

  // Gemini has its own request and answer.
  const gemini = [answer({ embedding: { values: [0.5, -1] } })];
  add("gemini-text", "gemini", { input: "hello" }, gemini, { model: "gemini-embedding-001" });
  add("gemini-prefixed", "gemini", { input: "hello" }, gemini, { model: "models/gemini-embedding-001" });
  add("gemini-many", "gemini", { input: ["a", "b"], dimensions: 64 }, [answer({ embeddings: [{ values: [1] }, { values: [2] }] })]);
  add("gemini-odd-items", "gemini", { input: ["a", 5, null, true, [1, 2], { x: 1 }, 1e21] }, [answer({ embeddings: [{ values: [1] }, {}] })]);
  add("gemini-key-escaped", "gemini", { input: "hello" }, gemini, { credentials: { apiKey: "a b/c+d&e=f'(~!*)é" } });
  add("gemini-access-token", "gemini", { input: "hello" }, gemini, { credentials: { apiKey: null, accessToken: "fake-access" } });
  add("gemini-already-list", "gemini", { input: "hello" }, ok);
  add("gemini-no-vector", "gemini", { input: "hello" }, [answer({})]);
  add("gemini-null-item", "gemini", { input: ["a"] }, [answer({ embeddings: [null] })]);
  add("google-ai-studio", "google_ai_studio", { input: "hello" }, gemini);

  // GitHub sends the short-lived Copilot token.
  add("github-copilot", "github", { input: "hello" }, ok, { credentials: { apiKey: null, accessToken: "fake-access", copilotToken: "fake-copilot" } });
  add("github-stored", "github", { input: "hello" }, ok, { credentials: { apiKey: null, accessToken: "fake-access", providerSpecificData: { copilotToken: "fake-stored" } } });
  add("github-access", "github", { input: "hello" }, ok, { credentials: { apiKey: null, accessToken: "fake-access" } });

  // Addresses the user sets.
  const at = (baseUrl) => ({ credentials: { providerSpecificData: { baseUrl } } });
  const addresses = [
    ["plain", "http://127.0.0.1:9/v1"], ["slash", "http://127.0.0.1:9/v1/"], ["slashes", "http://127.0.0.1:9/v1//"],
    ["full", "http://127.0.0.1:9/v1/embeddings"], ["full-slash", "http://127.0.0.1:9/v1/embeddings/"],
    ["spaces", "  http://127.0.0.1:9/v1  "], ["blank", "   "], ["empty", ""],
  ];
  for (const provider of ["openai-compatible-abc", "custom-embedding-abc", "selfhosted-embedding", "ollama-local"]) {
    for (const [label, value] of addresses) {
      const refused = provider === "selfhosted-embedding" && !value.trim();
      add(`address-${provider}-${label}`, provider, { input: "hello" }, refused ? [] : ok, at(value));
    }
    const refused = provider === "selfhosted-embedding";
    add(`address-${provider}-missing`, provider, { input: "hello" }, refused ? [] : ok);
  }
  add("ollama-no-key", "ollama-local", { input: "hello" }, ok, { credentials: { apiKey: null } });

  for (const provider of ["claude", "venice", "tokenrouter", "nope"]) {
    add(`unsupported-${provider}`, provider, { input: "hello" }, []);
  }

  // What a provider answers when it refuses.
  const refusals = [
    ["400", answer({ error: { message: "bad input", type: "invalid_request_error" } }, 400)],
    ["404-text", raw("not here", 404, "text/plain")],
    ["429", answer({ error: { message: "slow down" } }, 429)],
    ["500-html", raw("<html><title>Oops</title></html>", 500)],
    ["502-empty", raw("", 502)],
    ["error-string", answer({ error: "plain words" }, 400)],
    ["message-only", answer({ message: "top level" }, 422)],
    ["401", answer({ error: { message: "bad key" } }, 401)],
    ["403", answer({ error: { message: "no access" } }, 403)],
  ];
  for (const [label, step] of refusals) {
    for (const provider of ["openai", "gemini", "ollama-local"]) {
      add(`refused-${provider}-${label}`, provider, { input: "hello" }, [step]);
    }
  }
  add("answer-not-json", "openai", { input: "hello" }, [raw("hello", 200)]);
  add("answer-no-usage", "openai", { input: "hello" }, [answer({ object: "list", data: [vector(0)] })]);
  add("answer-numbers", "openai", { input: "hello" }, [{ status: 200, headers: JSON_TYPE, body: "{\"object\":\"list\",\"data\":[{\"embedding\":[1.0,1e21,1e-7,-0.0,0.1234567890123456789]}],\"usage\":{\"prompt_tokens\":5.0}}" }]);
  add("network-error", "openai", { input: "hello" }, [{ throw: "TypeError", message: "fetch failed" }]);
  add("network-cause", "openai", { input: "hello" }, [{ throw: "TypeError", message: "fetch failed", cause: { code: "ECONNREFUSED", message: "connect ECONNREFUSED" } }]);
  add("network-timeout", "openai", { input: "hello" }, [{ throw: "TimeoutError", message: "The operation was aborted due to timeout" }]);
  return cases;
}
