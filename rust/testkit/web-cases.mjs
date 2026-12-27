// The services and the questions of rust/testkit/web-http-diff.mjs. Every key is made up.

const long = "Lorem 😀 ipsum ".repeat(40);
const full = {
  title: "A <b>title</b>", name: "A name", url: "https://www.example.com/a?b=1", link: "http://example.com/l?x", snippet: "snippet é",
  description: "description", content: `content ${long}`, date: "2025-01-01", published_at: "at", published_date: "pd", publishedDate: "pD",
  publish_date: "p_d", page_age: "page", age: "age", favicon: "f", favicon_url: "fu", icon: "i", meta_url: { favicon: "mf" }, score: 1.7,
  highlights: ["highlight", "other"], text: long, raw_content: "raw", image: "im", image_url: "iu", imageUrl: "iU", thumbnail: "th",
  thumbnail_url: "tu", img_src: "is", type: "kind", source: "source", engines: ["a", null, 5], engine: "engine", category: "category",
  publisher: "publisher", authors: ["x", null, "y"], author: "author", media: "media", snippets: [1, "first"], markdown: "# md", html: "<p>",
  pagemap: { cse_image: [{ src: "ci" }], cse_thumbnail: [{ src: "ct" }], metatags: [{ "og:image": "og" }] },
};
const without = (...names) => Object.fromEntries(Object.entries(full).filter(([name]) => !names.includes(name)));
const items = [
  full,
  { ...without("link", "name", "snippet", "page_age", "meta_url", "highlights", "published_at", "publishedDate", "publish_date", "image_url", "thumbnail", "engines", "markdown", "authors"), score: 0.25, pagemap: { cse_thumbnail: [{ src: "ct" }] } },
  { ...without("title", "url", "content", "description", "date", "engine", "engines", "snippets", "markdown", "html", "text", "raw_content"), score: -3, pagemap: { metatags: [{ "og:image": "og" }] } },
  { title: "", url: "", score: "0.5", authors: [], engines: [], snippets: [], highlights: [] },
  {},
];
const tweets = [
  { id: "12/3", text: "hello 漢", createdAt: "then", author: { username: "a b", name: "Name" }, media: [{ x: 1 }, { mediaUrl: "https://m/1" }] },
  { id: 42, text: 5, author: { name: "Only name" }, media: "none" }, { author: { username: "nobody" } }, { id: "7", createdAt: 9 }, {},
];
const text = { choices: [{ message: { content: "An answer" } }], usage: { total_tokens: 12 } };
const call = (body) => ({ function: { arguments: typeof body === "string" ? body : JSON.stringify(body) } });
const hits = [{ url: "https://a", title: "A", snippet: "s", summary: "S" }, { link: "https://b", summary: "S" }, { title: "none" }];
const message = (extra, top = {}) => ({ ...text, choices: [{ message: { content: "An answer", ...extra } }], ...top });
const said = "Before the start. The sky is blue today. After it more words follow. ".repeat(12);
const support = (startIndex, endIndex, groundingChunkIndices, own = "The sky is blue today.") => ({ segment: { startIndex, endIndex, text: own }, groundingChunkIndices });
const gemini = {
  candidates: [{
    content: { parts: [{ text: said }, { thought: 1 }, { text: "End 😀" }] },
    groundingMetadata: {
      groundingChunks: [{ web: { uri: "https://a", title: "A" } }, { web: { url: "https://b" } }, {}, { web: { uri: "https://a", title: "Again" } }, { web: { title: "no url" } }],
      groundingSupports: [support(18, 40, [0, 1]), support(400, 422, [3, 2, 9, "0"]), support(780, 830, [1], ""), support(undefined, 5, [0], "No start"), {}],
    },
  }],
  usageMetadata: { totalTokenCount: 33 },
};
const note = (url) => ({ url, title: `about ${url}` });
const output = [{ type: "call" }, { content: [{ text: "One. ", annotations: [note("https://a"), { url_citation: note("https://b") }, {}] }, { text: "Two." }, { text: 3 }], results: hits }];

/** What each service answers: the usual answer and the sparse one. */
const services = {
  serper: [{ organic: items, news: items.slice(1), searchParameters: { totalResults: 9 } }, { organic: "no" }],
  "brave-search": [{ web: { results: items, totalCount: 7 }, news: { results: items } }, { results: items }],
  desearch: [{ data: items }, {}], exa: [{ results: items }, {}], tavily: [{ results: items }, { results: {} }],
  "google-pse": [{ items, searchInformation: { totalResults: "1230" } }, { queries: { request: [{ totalResults: "many" }] } }],
  linkup: [{ results: items }, {}], searchapi: [{ organic_results: items, search_information: { total_results: "55" } }, { top_stories: items }],
  youcom: [{ results: { web: items, news: items.slice(2) } }, { results: null }], searxng: [{ results: items }, {}],
  xquik: [{ tweets, has_next_page: true, next_cursor: "next" }, { next_cursor: "" }],
  tinyfish: [{ results: Array.from({ length: 10 }, (_, at) => ({ ...items[at % 5], title: `row ${at}` })), total_results: 80 }, {}],
  "ollama-search": [{ results: items }, items],
  glm: [{ result: { content: [{ type: "text", text: JSON.stringify({ results: items }) }] } }, { result: { content: [{ text: "not json" }] } }],
  gemini: [gemini, {}], antigravity: [{ response: gemini }, { candidates: [] }],
  xai: [{ output, usage: { total_tokens: 5 } }, { citations: ["https://c", "", null, { url: "https://d", title: "D", content: "text" }, { title: "x" }] }],
  "perplexity-agent": [{ output, usage: { total_tokens: 5 } }, { output: [{ results: [{}] }], citations: ["https://c"] }],
  kimi: [message({ tool_calls: [call({ search_results: hits }), call("{bad"), {}, call({ references: hits })] }), text],
  minimax: [{ ...text, web_search_results: hits }, message({ tool_calls: [call({ results: hits })] })],
  perplexity: [{ ...text, citations: ["https://a", { url: "https://b", title: "B" }] }, {}],
};
const page = { title: "Page", text: long, links: ["https://l"], author: "au", published_date: "pd", language: "en" };
const pages = {
  firecrawl: [{ data: { markdown: long, html: "<p>", metadata: { title: "Page" } } }, {}], tavily: [{ results: [{ raw_content: long }] }, {}],
  exa: [{ results: [{ text: long, title: "Page" }] }, { results: [] }], ollama: [{ title: "Page", content: long, links: ["https://l"] }, { content: 5 }],
  tinyfish: [{ results: [page] }, { errors: [{ error: "blocked", status: 451 }] }], "jina-reader": [`Title: Page\r\nURL: x\n\n${long}`, "\n# Heading \ntext"],
};

/** The fake provider: the key names the service, the question names the scene. */
export function serve(request, body) {
  const all = decodeURIComponent(`${request.url} ${JSON.stringify(request.headers)} ${body}`.replace(/%(?![0-9a-f]{2})/gi, "%25"));
  const [key, kind, name = "searxng"] = all.match(/fake-([a-z]+)-([a-z-]+)-\d/) ?? [];
  const scene = all.match(/scene-([a-z0-9]+)/)?.[1] ?? "full";
  const wanted = ["authorization", "x-api-key", "x-subscription-token", "x-goog-api-key", "x-respond-with", "content-type"];
  const headers = wanted.map((header) => request.headers[header]);
  if (name === "antigravity") headers.push(request.headers["user-agent"]);
  const seen = [request.method, request.url, ...headers, body.replace(/9r-\d+/, "9r-T")];
  const json = (status, value) => ({ seen, status, headers: { "content-type": "application/json; charset=utf-8" }, body: typeof value === "string" ? value : JSON.stringify(value) });
  if (kind === "refused") return json(401, { error: { message: "bad key" } });
  if (/^\d{3}$/.test(scene)) return json(Number(scene), { error: `it failed for ${key} ${long}`, message: "top" });
  if (scene === "object") return json(500, { error: { message: "inside", code: 7 } });
  if (scene === "text") return { seen, status: 503, headers: { "content-type": "text/plain" }, body: `busy ${long}${long}` };
  if (scene === "blank") return { seen, status: 500, headers: {}, body: "" };
  if (scene === "html") return { ...json(200, "<html>"), headers: { "content-type": "text/html" } };
  if (scene === "broken") return json(200, "{bad");
  if (scene === "null") return json(200, "null");
  if (scene === "loop" || (scene === "moved" && !request.url.includes("hop=1"))) return { seen, status: 307, headers: { location: `${request.url}${request.url.includes("?") ? "&" : "?"}hop=1` }, body: "" };
  if (scene === "inside") return { seen, status: 302, headers: { location: "http://127.0.0.1:9/secret" }, body: "" };
  const sparse = scene === "sparse" ? 1 : 0;
  const reads = /\/(extract|contents|scrape|web_fetch)/.test(request.url) || name === "jina-reader" || (name === "tinyfish" && request.method === "POST");
  const service = name === "ollama" && !reads ? "ollama-search" : name;
  const answer = (reads ? pages : services)[service]?.[sparse];
  if (reads && name === "jina-reader") return { seen, status: 200, headers: { "content-type": "text/plain" }, body: answer };
  return answer ? json(200, answer) : json(404, { error: `no service ${service}` });
}

const search = Object.keys(services);
const dedicated = search.slice(0, 14);
const chats = search.slice(14);

export async function setUp(store, machine) {
  const add = (provider, kind, at = 1, extra = {}) => store.createProviderConnection({ provider, authType: "apikey", name: `${provider}-${at}`, apiKey: `fake-${kind}-${provider}-${at}`, isActive: true, priority: at, ...extra });
  for (const id of new Set([...search, ...Object.keys(pages), "openai", "vercel-ai-gateway"])) {
    if (["searxng", "ollama-search", "antigravity", "exa"].includes(id)) continue;
    await add(id, "good", 1, id === "google-pse" ? { providerSpecificData: { cx: "saved-cx" } } : {});
  }
  // The first account refuses, the second one answers.
  await add("exa", "refused", 1);
  await add("exa", "good", 2);
  await store.createProviderConnection({ provider: "antigravity", authType: "oauth", name: "ag", email: "a@example.com", accessToken: "fake-good-antigravity-1", refreshToken: "fake-refresh", projectId: "project-1", expiresAt: "2099-01-01T00:00:00.000Z", isActive: true, priority: 1 });
  await store.createCombo({ name: "find", kind: "webSearch", models: ["nobody", "tavily"] });
  await store.createCombo({ name: "read", kind: "webFetch", models: ["linkup", "firecrawl"] });
  await store.createCombo({ name: "nothing", models: ["nobody", "claude"] });
  const limited = await store.createApiKey("limited", machine);
  await store.updateApiKey(limited.id, { access: { restricted: true, allow: ["tavily", "find"] } });
  return limited.key;
}

const find = (provider, extra = {}) => JSON.stringify({ provider, query: "blue sky", ...extra });
const get = (provider, extra = {}) => JSON.stringify({ provider, url: "https://1.1.1.1/page", ...extra });
const options = {
  "max 3": { max_results: 3 }, "max text": { max_results: "2" }, "max big": { max_results: 1000 }, "max zero": { max_results: 0 }, "max minus": { max_results: -1 }, "max fraction": { max_results: 2.5 }, "max word": { max_results: "x" },
  news: { search_type: "news" }, papers: { search_type: "research_paper" }, place: { country: "VN", language: "vi" },
  "any time": { time_range: "any" }, day: { time_range: "day" }, week: { time_range: "week" }, month: { time_range: "month" }, year: { time_range: "year" }, "odd time": { time_range: "decade" },
  "offset 12": { offset: 12, max_results: 5 }, "offset 5": { offset: 5 }, "offset 8": { offset: 8 }, "offset 110": { offset: 110 }, "offset 1.5": { offset: 1.5 }, "offset minus": { offset: -4 }, "offset text": { offset: "3" },
  sites: { domain_filter: ["a.com", "-b.com", "c.com", "-d.com"] }, "sites text": { domain_filter: "a.com" },
  whole: { content_options: { full_page: true } }, "whole markdown": { content_options: { full_page: true, format: "markdown" }, search_type: "news" },
  own: { provider_options: { cx: " my-cx ", depth: "deep", queryType: "Top", cursor: "c1" } }, "own odd": { provider_options: { cx: "", depth: "x", queryType: "Best" } },
  words: { query: " ａ  b\n&c=d é漢😀 " }, sparse: { query: "scene-sparse" },
};

/** `[name, target, body, headers]`; the last ones lock their account, so each has a service of its own. */
export function requests(limitedKey) {
  const limited = { authorization: `Bearer ${limitedKey}` };
  const out = [];
  const ask = (name, body, headers = {}) => out.push([`search: ${name}`, "/v1/search", body, headers]);
  const read = (name, body, headers = {}) => out.push([`fetch: ${name}`, "/v1/web/fetch", body, headers]);
  for (const [say, valid] of [[ask, { query: "x" }], [read, { url: "https://1.1.1.1/" }]]) {
    for (const [name, body] of [["bad json", "{bad"], ["empty", ""], ["number", "5"], ["list", "[]"], ["nothing", "{}"]]) say(name, body);
    for (const provider of [undefined, "", 5, "nobody", "claude", "tavily/search", "TAVILY", "read-nothing", "nothing"]) say(`provider ${provider}`, JSON.stringify({ provider, ...valid }));
    say("by model", JSON.stringify({ model: "tavily", ...valid }));
    say("both", JSON.stringify({ provider: "tavily", model: "nobody", ...valid }));
    for (const provider of ["tavily", "exa", "find", "read", "nobody"]) say(`limited key ${provider}`, JSON.stringify({ provider, ...valid }), limited);
  }
  for (const query of [undefined, "", "  ", 5, "\u0007", "a\u0000b", "\ufeff", "\u000bx"]) ask(`query ${JSON.stringify(query)}`, find("tavily", { query }));
  for (const url of [undefined, "", 5, "x", "https://", "http://127.0.0.1/", "http://localhost./", "http://2130706433/", "http://[::1]/", "http://10.0.0.1/", "http://a.internal/", "http://169.254.169.254/x"]) read(`url ${url}`, get("tavily", { url }));
  // xquik and tinyfish refuse some options without asking; that locks nothing.
  for (const provider of dedicated) for (const [name, extra] of Object.entries(options)) ask(`${provider} ${name}`, find(provider, extra));
  for (const provider of dedicated) ask(provider, find(provider));
  for (const alias of ["brave", "gpse", "pa", "pplx", "ag", "vercel", "openai"]) ask(`alias ${alias}`, find(alias));
  for (const provider of chats) for (const name of ["max 3", "max text", "max minus", "max fraction", "words", "sparse"]) ask(`${provider} ${name}`, find(provider, options[name]));
  for (const baseUrl of ["http://127.0.0.1:1/x", "http://10.0.0.1", "http://[::1]:8888", "ftp://a", "localhost:8888", "nonsense", "//a", ":a", "http://localhost:8888/custom/", "http://localhost:8888/deep/search//", " "]) ask(`searxng at ${baseUrl}`, find("searxng", { provider_options: { baseUrl } }));
  for (const scene of ["429", "500", "html", "null", "loop", "moved", "inside", "blank"]) ask(`searxng ${scene}`, find("searxng", { query: `scene-${scene}` }));
  ask("combo", find("find"));
  read("combo", get("read"));
  for (const provider of Object.keys(pages)) {
    read(provider, get(provider));
    for (const format of ["markdown", "text", "html", "pdf", "", 5]) read(`${provider} as ${format}`, get(provider, { format }));
    for (const max of [10, "7", 0, -1, 6.9, "x"]) read(`${provider} max ${max}`, get(provider, { max_characters: max }));
  }
  const scenes = { serper: "429", "brave-search": "500", desearch: "moved", linkup: "loop", searchapi: "html", youcom: "null", xquik: "402", tinyfish: "400", glm: "broken", "google-pse": "403", "ollama-search": "moved", tavily: "inside", exa: "404",
    gemini: "429", antigravity: "object", xai: "html", kimi: "500", minimax: "blank", perplexity: "text", "perplexity-agent": "null" };
  for (const [provider, scene] of Object.entries(scenes)) for (const turn of [1, 2]) ask(`${provider} ${scene} ${turn}`, find(provider, { query: `scene-${scene}` }));
  const failures = { firecrawl: ["sparse", "500"], tavily: ["sparse", "object"], exa: ["sparse", "html", "null", "401"], ollama: ["sparse", "text"], tinyfish: ["html", "sparse"], "jina-reader": ["sparse", "text"] };
  for (const [provider, list] of Object.entries(failures)) for (const scene of list) for (const turn of [1, 2]) read(`${provider} ${scene} ${turn}`, get(provider, { url: `https://1.1.1.1/scene-${scene}` }));
  // The key of a chat provider searches for it, and its lock is for searching only.
  ask("ollama-search after", find("ollama-search"));
  return out;
}
