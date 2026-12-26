// The transcription half of rust/testkit/media-http-diff.mjs. The length of the sound chooses the
// answer, because ChatGPT receives nothing else from the client.
import { createHash } from "node:crypto";
import { tone } from "./transcription.mjs";

const LENGTHS = { good: 0.1, refused: 0.2, limited: 0.3, broken: 0.4 };
const boundary = "media-http-diff";

/** One request to the fake transcription service, or null for another address. */
export function transcriber(request, raw) {
  if (request.url !== "/backend-api/transcribe") return null;
  const { authorization } = request.headers;
  const mark = /boundary=(.+)$/.exec(request.headers["content-type"])[1];
  const plain = raw.toString("latin1").replaceAll(mark, "MARK");
  const names = ["chatgpt-account-id", "user-agent", "content-length"];
  const seen = [request.method, request.url, authorization, names.map((name) => request.headers[name]), createHash("sha256").update(plain, "latin1").digest("hex").slice(0, 12)];
  const seconds = (plain.length - plain.indexOf("RIFF") - 44) / 48000;
  const [kind] = Object.entries(LENGTHS).find(([, length]) => Math.abs(length - seconds) < 0.04) ?? ["good"];
  const refusals = { refused: 400, broken: 500, limited: authorization === "Bearer fake-free" ? 429 : null };
  const status = refusals[kind];
  return { seen, status: status ?? 200, body: JSON.stringify(status ? { error: "private" } : { text: "Xin chào", account: "private" }) };
}

const part = (name, value, extra = "") => Buffer.concat([Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${name}"${extra}\r\n\r\n`), Buffer.from(value), Buffer.from("\r\n")]);
const file = (bytes) => part("file", bytes, '; filename="a.wav"');
const form = (...parts) => Buffer.concat([...parts, Buffer.from(`--${boundary}--\r\n`)]);

export function transcriptionRequests(restricted) {
  const kind = { "content-type": `multipart/form-data; boundary=${boundary}` };
  const limited = { ...kind, authorization: `Bearer ${restricted}` };
  const ask = (model, seconds = LENGTHS.good, ...more) => form(part("model", model), file(tone(seconds)), ...more);
  const good = "cx/transcribe";
  return [
    ["not a form", "{}", {}], ["cut off", ask(good).subarray(0, 200), kind], ["no fields", form(), kind],
    ["no model", form(file(tone(0.1))), kind], ["empty model", ask(""), kind], ["no file", form(part("model", good)), kind], ["empty text file", form(part("model", good), part("file", "")), kind],
    ["other Codex model", ask("cx/gpt-5.5"), kind], ["other Codex model denied", ask("cx/gpt-5.5"), limited], ["not a transcriber", ask("claude/claude-sonnet-4-5"), kind], ["no provider", ask("nobody/x"), kind],
    ["ok", ask(good), kind], ["full id", ask("codex/transcribe"), kind], ["text", ask(good, 0.1, part("response_format", "text")), kind],
    ["language", ask(good, 0.1, part("language", "vi")), kind], ["not audio", form(part("model", good), file("noise")), kind], ["key denied", ask(good), limited],
    ["sound refused", ask(good, LENGTHS.refused), kind], ["next account", ask(good, LENGTHS.limited), kind], ["next account again", ask(good), kind],
    ["broken", ask(good, LENGTHS.broken), kind], ["still locked", ask(good), kind],
  ].map(([name, body, headers]) => [`transcription: ${name}`, body, headers, "/v1/audio/transcriptions"]);
}
