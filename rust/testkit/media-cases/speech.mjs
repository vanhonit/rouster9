// Speech cases of rust/testkit/media-diff.mjs: Microsoft Edge and Google Translate, the services
// that need no account. Every page, token and sound here is made up.
const page = (body, cookies = []) => ({ status: 200, headers: cookies.map((value) => ["set-cookie", value]), body });
const bing = (key = "1699999999", token = '"tok-en_1"') => page(`<script>var params_AbusePreventionHelper = [${key},${token},3600000];</script>`, ["MUID=abc; path=/; secure", "_EDGE_S=x=1; HttpOnly"]);
const sound = { status: 200, headers: { "content-type": "audio/mpeg" }, body: "s".repeat(1024) };
const google = page('<script>{"FdrFJe":"-123456","cfb2h":"boq_translate_1.2"}</script>');
const audio = "QUJD".repeat(30);
const spoken = (inner = JSON.stringify([audio])) => ({ status: 200, headers: {}, body: `)]}'\n\n999\n${JSON.stringify([["wrb.fr", "jQ1olc", inner]])}\n25\n` });
const unreachable = { throw: "TypeError", message: "fetch failed", cause: { code: "ECONNREFUSED", message: "connect ECONNREFUSED" } };

export function speechCases() {
  const cases = [];
  const add = (id, provider, model, input, upstream, extra = {}) => cases.push({
    id: `speech-${id}`, kind: "speech", provider, model, body: { input, ...(extra.format && { response_format: extra.format }) }, credentials: null, upstream, looseError: extra.looseError ?? false,
  });
  const edge = (id, input, upstream, extra = {}) => add(`edge-${id}`, "edge-tts", extra.voice ?? "vi-VN-HoaiMyNeural", input, upstream, extra);
  const translate = (id, input, upstream, extra = {}) => add(`google-${id}`, "google-tts", extra.voice ?? "vi", input, upstream, extra);

  for (const input of ["", "   ", "\n\t", null]) edge(`empty-${JSON.stringify(input)}`, input, []);
  const texts = { plain: "hello", trimmed: "  hello \n", accents: "Xin chào, thế giới 漢 😀", markup: "Tom & Jerry <b>\"now\"</b> 'x'", signs: "a+b=c 100% ~!*()_-.@^/\\ “q” 【z】", commas: "a, b, c,d", "\u2028": "line\u2028end" };
  for (const [name, text] of Object.entries(texts)) {
    edge(`text-${name}`, text, [bing(), sound]);
    translate(`text-${name}`, text, [google, spoken()]);
  }
  for (const voice of ["", "en-US-GuyNeural", "en-US-Female", "MALE", "de", "zh-CN-liaoning-XiaobeiNeural", "a'b"]) edge(`voice-${voice}`, "hello", [bing(), sound], { voice });
  for (const voice of ["", "en", "zh-CN", "a b&c"]) translate(`voice-${voice}`, "hello", [google, spoken()], { voice });
  for (const format of ["json", "mp3", "wav"]) {
    edge(`format-${format}`, "hello", [bing(), sound], { format });
    translate(`format-${format}`, "hello", [google, spoken()], { format });
  }

  // The Bing page and its token.
  edge("no-cookie", "hello", [page("params_AbusePreventionHelper=[1,2,3]"), sound]);
  edge("spaces", "hello", [bing(" 17 ", ' "a b" '), sound]);
  edge("no-token", "hello", [page("<html></html>")]);
  edge("short-token", "hello", [page("params_AbusePreventionHelper = [1,2]")]);
  edge("page-refused", "hello", [{ status: 503, headers: {}, body: "busy" }]);
  edge("page-unreachable", "hello", [unreachable]);
  for (const status of [429, 403]) {
    edge(`renewed-${status}`, "hello", [bing(), { status, headers: {}, body: "" }, bing("2", '"second"'), sound]);
    edge(`renewed-twice-${status}`, "hello", [bing(), { status, headers: {}, body: "" }, bing("2"), { status, headers: {}, body: "again" }]);
  }
  edge("renewal-fails", "hello", [bing(), { status: 429, headers: {}, body: "" }, page("nothing")]);
  edge("refused", "hello", [bing(), { status: 400, headers: {}, body: "bad voice" }]);
  edge("refused-empty", "hello", [bing(), { status: 500, headers: {}, body: "" }]);
  edge("unreachable", "hello", [bing(), unreachable]);
  edge("too-short", "hello", [bing(), { ...sound, body: "s".repeat(1023) }]);

  // The Google page, its token and the wrapped answer.
  translate("no-token", "hello", [page("<html></html>")]);
  translate("half-token", "hello", [page('{"FdrFJe":"1"}')]);
  translate("empty-token", "hello", [page('{"FdrFJe":"","cfb2h":"b"}')]);
  translate("page-refused", "hello", [{ status: 429, headers: {}, body: "" }]);
  translate("page-unreachable", "hello", [unreachable]);
  translate("refused", "hello", [google, { status: 400, headers: {}, body: "no" }]);
  translate("unreachable", "hello", [google, unreachable]);
  for (const [name, inner] of Object.entries({ empty: [], null: [null], blank: [""], short: ["QUJD"], number: [5] })) translate(`audio-${name}`, "hello", [google, spoken(JSON.stringify(inner))], { looseError: name === "number" });
  // The original answers the words of V8's JSON parser; the port says what is wrong.
  translate("no-lines", "hello", [google, page("")], { looseError: true });
  translate("not-json", "hello", [google, page("a\nb\nc\nd")], { looseError: true });
  translate("no-row", "hello", [google, page("a\nb\nc\n[]")], { looseError: true });
  translate("null-row", "hello", [google, spoken(null)], { looseError: true });
  translate("null-inner", "hello", [google, spoken("null")], { looseError: true });
  return cases;
}
