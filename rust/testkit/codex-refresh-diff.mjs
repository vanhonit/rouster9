// Codex token refresh, the original against rust/nr-executors/src/token_refresh.rs, over a scripted
// login server. Every token here is fake and nothing reaches the network.
// Usage: node --no-warnings --import ./rust/testkit/f2-loader-register.mjs rust/testkit/codex-refresh-diff.mjs [--selftest]
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const clockStart = 1_790_000_000_000;

// ---------------------------------------------------------------- the cases
const creds = (id, extra = {}) => ({ connectionId: `conn-${id}`, refreshToken: `fake-rt-${id}`, accessToken: `fake-at-${id}`, idToken: `fake-id-${id}`, ...extra });
const good = (id, extra = {}) => ({ status: 200, body: JSON.stringify({ access_token: `new-at-${id}`, refresh_token: `new-rt-${id}`, id_token: `new-id-${id}`, expires_in: 3600, ...extra }) });
const once = (id, answer, extra) => ({ id, answers: [answer], steps: [{ calls: [creds(id, extra)] }] });
const refusal = (id, status, body) => once(id, { status, body: typeof body === "string" ? body : JSON.stringify(body) });

const claudeOnce = (id, answer, extra) => ({ ...once(id, answer, extra), provider: "claude" });
const cases = [
  claudeOnce("claude-rotated", good("claude-rotated")),
  claudeOnce("claude-not-rotated", { status: 200, body: JSON.stringify({ access_token: "new-at", expires_in: 3600 }) }),
  claudeOnce("claude-empty-object", { status: 200, body: "{}" }),
  claudeOnce("claude-invalid-json", { status: 200, body: "<html>" }),
  claudeOnce("claude-null-json", { status: 200, body: "null" }),
  claudeOnce("claude-refused", { status: 401, body: JSON.stringify({ error: "invalid_grant" }) }),
  claudeOnce("claude-rate-limit", { status: 429, body: "busy" }),
  claudeOnce("claude-network", { throw: "fetch failed" }),
  { ...claudeOnce("claude-recent", good("claude-recent")), steps: [{ calls: [creds("claude-recent")] }, { advanceMs: 9000, calls: [creds("claude-recent")] }] },
  { ...claudeOnce("claude-concurrent", good("claude-concurrent")), steps: [{ calls: [creds("claude-concurrent"), creds("claude-concurrent")] }] },
  { ...claudeOnce("claude-same-token-two-connections", good("shared")), steps: [{ calls: [creds("shared"), creds("shared", { connectionId: "conn-other" })] }] },
  once("rotated", good("rotated")),
  once("not-rotated", { status: 200, body: JSON.stringify({ access_token: "new-at", expires_in: 3600 }) }),
  once("empty-rotated", good("empty-rotated", { refresh_token: "" })),
  once("no-expiry", good("no-expiry", { expires_in: undefined })),
  once("text-expiry", good("text-expiry", { expires_in: "900" })),
  once("null-id-token", good("null-id-token", { id_token: null })),
  once("specific-data", good("specific-data"), { providerSpecificData: { workspaceId: "ws" } }),
  once("empty-object", { status: 200, body: "{}" }),
  once("null-json", { status: 200, body: "null" }),
  once("not-json", { status: 200, body: "<html>" }),
  once("network", { throw: "fetch failed" }),
  once("odd-characters", good("odd-characters"), { refreshToken: "fake \"rt\" é 😀" }),
  refusal("reused", 401, { error: { code: "refresh_token_reused", message: "used" } }),
  refusal("expired", 401, { error: { code: "refresh_token_expired" } }),
  refusal("invalidated", 400, { error_code: "refresh_token_invalidated" }),
  refusal("grant", 400, { error: "invalid_grant", error_description: "gone" }),
  refusal("grant-in-text", 400, "plain INVALID_GRANT text"),
  refusal("grant-in-message", 400, { message: "saw invalid_grant" }),
  refusal("nested-without-code", 400, { error: { message: "invalid_grant" } }),
  refusal("server-error", 500, "oops"),
  refusal("rate-limit", 429, { error: { code: "rate_limited" } }),
  refusal("empty-refusal", 503, ""),
  { id: "no-token", answers: [], steps: [{ calls: [{ connectionId: "conn-no-token" }, null] }] },
  // One login, many requests at the same moment: one call to the server.
  { id: "same-connection", answers: [good("same-connection")], steps: [{ calls: [creds("same-connection"), creds("same-connection"), creds("same-connection")] }] },
  { id: "same-token-two-connections", answers: [good("shared")], steps: [{ calls: [creds("shared"), creds("shared", { connectionId: "conn-other" })] }] },
  { id: "two-accounts", answers: [good("one"), good("two")], steps: [{ calls: [creds("one"), creds("two")] }] },
  { id: "no-connection-id", answers: [good("anon")], steps: [{ calls: [creds("anon", { connectionId: "", email: "a@example.test" }), creds("anon", { connectionId: undefined, email: "a@example.test" })] }] },
  // A request that still holds the old token right after a refresh gets the same answer.
  { id: "stale-within-ten-seconds", answers: [good("stale")], steps: [{ calls: [creds("stale")] }, { advanceMs: 9000, calls: [creds("stale")] }] },
  { id: "after-ten-seconds", answers: [good("late"), refusal("x", 401, { error: { code: "refresh_token_reused" } }).answers[0]], steps: [{ calls: [creds("late")] }, { advanceMs: 10001, calls: [creds("late")] }] },
  { id: "failure-is-kept-too", answers: [{ throw: "fetch failed" }, good("retry")], steps: [{ calls: [creds("retry")] }, { advanceMs: 1000, calls: [creds("retry")] }, { advanceMs: 10001, calls: [creds("retry")] }] },
];

// ---------------------------------------------------------------- the original
const state = { clock: 0, rows: [], answers: [] };
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args) { if (args.length) super(...args); else super(++state.clock); }
  static now() { return ++state.clock; }
};
const { refreshProviderCredentials } = await import("../../open-sse/services/oauthCredentialManager.js");
globalThis.fetch = async (url, options) => {
  state.rows.push({ ev: "fetch", method: options.method, url: String(url), headers: Object.entries(options.headers), body: options.body });
  const answer = state.answers.shift();
  for (let i = 0; i < 5; i++) await new Promise((resolve) => setImmediate(resolve));
  if (!answer) throw new Error("no scripted answer left");
  if (answer.throw) throw new TypeError(answer.throw);
  return new Response(answer.body, { status: answer.status });
};
const log = Object.fromEntries(["debug", "info", "warn", "error"].map((level) => [level, (tag, msg, data) => {
  // Two texts differ on purpose: Rust prints no part of an answer, and prints the status.
  let text = msg;
  if (/^Network error .*(JSON|Cannot read prop)/.test(msg)) text = "Network error refreshing Codex token: the answer is not JSON";
  if (msg === "Failed to refresh Codex token") text += ` (status ${data.status})`;
  state.rows.push({ ev: "log", level, tag, msg: text });
}]));

const node = [];
for (const test of cases) {
  Object.assign(state, { clock: clockStart, rows: [], answers: structuredClone(test.answers) });
  for (const step of test.steps) {
    state.clock += step.advanceMs ?? 0;
    const calls = JSON.parse(JSON.stringify(step.calls));
    const results = await Promise.all(calls.map((c) => refreshProviderCredentials(test.provider || "codex", c, log).then((ok) => ({ ok }), (e) => ({ err: e.name }))));
    state.rows.push({ ev: "results", results });
  }
  node.push(JSON.stringify({ id: test.id, rows: state.rows, unusedAnswers: state.answers.length }));
}
globalThis.Date = RealDate;

// ---------------------------------------------------------------- the port
const dir = mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "codex-refresh-"));
const [input, output] = [path.join(dir, "cases.json"), path.join(dir, "rust.jsonl")];
writeFileSync(input, JSON.stringify({ clockStart, cases }));
const args = ["run", "--quiet", "--manifest-path", "rust/nr-executors/Cargo.toml", "--example", "token_refresh_probe", "--", input, output];
const run = spawnSync("cargo", args, { cwd: root, encoding: "utf8" });
if (run.status !== 0) {
  console.error(run.stderr);
  process.exit(1);
}
const rust = readFileSync(output, "utf8").trimEnd().split("\n");
if (process.argv.includes("--selftest")) rust[0] = rust[0].replace("new-at", "bad-at");

const red = cases.map((test, i) => i).filter((i) => node[i] !== rust[i]);
for (const i of red.slice(0, 6)) console.log(`RED ${cases[i].id}\n  node: ${node[i]}\n  rust: ${rust[i]}`);
if (process.argv.includes("--selftest")) {
  const ok = red.includes(0);
  console.log(ok ? "SELFTEST PASS: a changed answer is seen" : "SELFTEST FAIL");
  process.exit(ok ? 0 : 1);
}
console.log(`CODEX REFRESH ${red.length ? "FAIL" : "PASS"} ${cases.length - red.length}/${cases.length}`);
process.exit(red.length ? 1 : 0);
