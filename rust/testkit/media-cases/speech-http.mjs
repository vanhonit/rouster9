// The speech half of rust/testkit/media-http-diff.mjs: fake Bing and Google Translate pages.
const audio = "QUJD".repeat(30);

/** One request to the fake services, or null for another provider. */
export function speechService(request, text) {
  const seen = [request.method, request.url.replace(/_reqid=\d+/, "_reqid=N"), ["cookie", "referer", "origin", "content-type"].map((name) => request.headers[name]), text];
  const answer = (status, body, headers = {}) => ({ seen, status, body, headers });
  if (request.url === "/translator") return answer(200, 'params_AbusePreventionHelper = [17,"token",3600];', { "set-cookie": ["a=1; path=/", "b=2; secure"] });
  if (request.url.startsWith("/tfettts")) return text.includes("xx-XX") ? answer(400, "no such voice") : answer(200, "s".repeat(2000), { "content-type": "audio/mpeg" });
  if (request.url === "/") return answer(200, '{"FdrFJe":"-5","cfb2h":"build"}');
  if (request.url.startsWith("/_/TranslateWebserverUi/")) return answer(200, `)]}'\n\n9\n${JSON.stringify([["wrb.fr", "jQ1olc", JSON.stringify([audio])]])}\n`);
  return null;
}

export async function setUpSpeech(store) {
  await store.createCombo({ name: "voices", models: ["edge-tts/xx-XX-Nobody", "google-tts/vi"] });
  await store.createCombo({ name: "mute", models: ["edge-tts/xx-XX-Nobody", "nobody/x"] });
}

export function speechRequests(restricted) {
  const ask = (model, extra) => JSON.stringify({ model, input: "Xin chào, 漢", ...extra });
  const limited = { authorization: `Bearer ${restricted}` };
  const voice = "edge-tts/vi-VN-HoaiMyNeural";
  return [
    ["bad json", "{bad"], ["number body", "5"], ["no model", "{}"], ["no input", JSON.stringify({ model: voice })], ["blank input", ask(voice, { input: "  " })],
    ["edge", ask(voice)], ["edge json", ask(voice, { response_format: "json" })], ["edge json by query", ask(voice), {}, "?response_format=json"], ["query wins", ask(voice, { response_format: "json" }), {}, "?response_format=mp3"], ["empty query", ask(voice, { response_format: "json" }), {}, "?response_format="],
    ["edge refused", ask("edge-tts/xx-XX-Nobody")], ["google", ask("google-tts/vi")], ["google json", ask("google-tts/en", { response_format: "json" })],
    ["not a voice", ask("claude/claude-sonnet-4-5")], ["no provider", ask("nobody/x")],
    ["combo", ask("voices")], ["combo mute", ask("mute")], ["key denied", ask(voice), limited], ["key denied combo", ask("voices"), limited],
  ].map(([name, body, headers = {}, query = ""]) => [`speech: ${name}`, body, headers, `/v1/audio/speech${query}`]);
}
