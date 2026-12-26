// Transcription cases of rust/testkit/media-diff.mjs: Codex, with sounds made here and a real `ffmpeg`
// on both sides. Every login and answer is made up.

/** A quiet 8-bit WAV with a slow ramp, so a wrong conversion shows. */
export function tone(seconds, { rate = 8000, channels = 1 } = {}) {
  const size = Math.floor(rate * seconds) * channels;
  const wav = Buffer.alloc(44 + size);
  wav.write("RIFF"); wav.writeUInt32LE(36 + size, 4); wav.write("WAVEfmt ", 8);
  wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(channels, 22); wav.writeUInt32LE(rate, 24);
  wav.writeUInt32LE(rate * channels, 28); wav.writeUInt16LE(channels, 32); wav.writeUInt16LE(8, 34); wav.write("data", 36); wav.writeUInt32LE(size, 40);
  for (let i = 0; i < size; i += 1) wav[44 + i] = 118 + (i % 21);
  return wav;
}

const text = (name, value) => ({ name, value });
const file = (bytes, name = "file") => ({ name, fileName: "secret-name.wav", b64: Buffer.from(bytes).toString("base64") });
const reply = (body, extra = {}) => ({ status: 200, headers: { "content-type": "application/json" }, body: typeof body === "string" ? body : JSON.stringify(body), ...extra });

/** The parts as the `FormData` of the original. */
export function formOf(parts) {
  const form = new FormData();
  for (const part of parts) {
    if (part.b64 === undefined) form.append(part.name, part.value);
    else form.append(part.name, new File([Buffer.from(part.b64, "base64")], part.fileName, { type: "audio/wav" }));
  }
  return form;
}

export function transcriptionCases() {
  const cases = [];
  const login = { authType: "oauth", accessToken: "fake-token", providerSpecificData: { chatgptAccountId: "account-1", baseUrl: "https://untrusted.invalid" } };
  const model = text("model", "cx/transcribe");
  const sound = file(tone(0.05));
  const add = (id, parts, upstream = [], credentials = login) => cases.push({ id: `transcription-${id}`, kind: "transcription", provider: "codex", model: "transcribe", body: { parts }, credentials, upstream });
  const hello = reply({ text: "Xin chào 漢 😀", account: "private", segments: [{ start: 0 }] });
  const asText = text("response_format", "text");

  add("json", [model, sound], [hello]);
  add("text", [model, sound, asText], [hello]);
  add("json-named", [model, sound, text("response_format", "json")], [hello]);
  add("format-empty", [model, sound, text("response_format", "")], [hello]);
  add("empty-fields", [model, sound, text("language", ""), text("prompt", ""), text("temperature", "")], [hello]);
  add("stereo-48k", [model, file(tone(0.05, { rate: 48000, channels: 2 }))], [hello]);

  // Refused before anything is sent.
  for (const format of ["srt", "verbose_json", "TEXT"]) add(`format-${format}`, [model, sound, text("response_format", format)]);
  for (const name of ["language", "prompt", "temperature"]) add(`field-${name}`, [model, sound, text(name, "0")]);
  add("field-unknown", [model, sound, text("timestamp_granularities[]", "word")]);
  add("field-twice", [model, model, sound]);
  add("file-twice", [model, sound, sound]);
  add("file-as-text", [model, text("file", "abc")]);
  add("file-as-format", [model, sound, file("json", "response_format")]);
  add("file-as-language", [model, sound, file("", "language")]);
  add("file-empty", [model, file("")]);
  add("file-missing", [model]);
  add("not-audio", [model, file("this is not audio")]);
  // A playlist names other files; the list of allowed formats must stop it.
  add("playlist", [model, file("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n/etc/hosts\n#EXT-X-ENDLIST\n")]);
  add("concat", [model, file("ffconcat version 1.0\nfile '/etc/hosts'\n")]);
  add("no-sound", [model, file(tone(0))]);
  add("too-long", [model, file(tone(121))]);

  // The account.
  const logins = {
    apikey: { ...login, authType: "apikey" }, "no-token": { ...login, accessToken: undefined }, "odd-token": { ...login, accessToken: "a b" }, "line-token": { ...login, accessToken: "a\nb" },
    "no-account": { ...login, providerSpecificData: {} }, "odd-account": { ...login, providerSpecificData: { accountId: "a b" } }, "number-account": { ...login, providerSpecificData: { accountId: 5 } }, "long-account": { ...login, providerSpecificData: { accountId: "a".repeat(257) } },
  };
  for (const [name, credentials] of Object.entries(logins)) add(`login-${name}`, [model, sound], [], credentials);
  add("login-none", [model, sound], [], null);
  add("login-workspace", [model, sound], [hello], { ...login, providerSpecificData: { workspaceId: "w", chatgptAccountId: "c", accountId: "a" } });
  add("login-account", [model, sound], [hello], { ...login, providerSpecificData: { workspaceId: "", accountId: "a".repeat(256) } });

  // What ChatGPT may answer.
  for (const status of [302, 400, 401, 403, 413, 429, 500, 503]) add(`status-${status}`, [model, sound], [reply({ error: { message: "a private reason" } }, { status })]);
  add("status-204", [model, sound], [{ status: 204, headers: {} }]);
  add("status-201", [model, sound], [{ ...hello, status: 201 }]);
  add("unreachable", [model, sound], [{ throw: "TypeError", message: "fetch failed", cause: { code: "ECONNREFUSED", message: "connect ECONNREFUSED" } }]);
  for (const [name, body] of Object.entries({ html: "<html>", empty: "", null: "null", list: "[]", number: { text: 5 }, missing: {} })) add(`answer-${name}`, [model, sound], [reply(body)]);
  add("answer-blank", [model, sound], [reply({ text: "" })]);
  add("answer-blank-text", [model, sound, asText], [reply({ text: "" })]);
  add("answer-longest", [model, sound], [reply({ text: "a".repeat(250_000) })]);
  add("answer-too-long", [model, sound], [reply({ text: "a".repeat(250_001) })]);
  add("answer-emoji-too-long", [model, sound], [reply({ text: "😀".repeat(125_001) })]);
  add("answer-too-big", [model, sound], [reply({ text: "a", more: "b".repeat(1024 * 1024) })]);
  add("answer-in-pieces", [model, sound], [{ status: 200, headers: {}, chunks: [{ text: '{"te' }, { text: 'xt":"hi"}' }] }]);
  return cases;
}
