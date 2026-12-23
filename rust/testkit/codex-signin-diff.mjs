// The Codex browser sign-in, the original src/lib/oauth/providers/codex.js against
// rust/nr-auth/src/{oauth,codex_login}.rs: the link the browser opens, the code exchange and the
// account row. Every token here is fake and nothing reaches the network.
// Usage: node --no-warnings --import ./rust/testkit/d1-loader-register.mjs rust/testkit/codex-signin-diff.mjs [--selftest]
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const now = 1_790_000_000_000;
const { default: codex } = await import("../../src/lib/oauth/providers/codex.js");

const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
const jwt = (claims) => `${part({ alg: "none" })}.${part(claims)}.sig`;
const auth = (extra) => ({ "https://api.openai.com/auth": extra });
const full = { chatgpt_account_id: "acct-1", chatgpt_plan_type: "plus" };
const tokens = (extra) => ({ access_token: "fake-at", refresh_token: "fake-rt", expires_in: 3600, ...extra });
const answers = [
  tokens({ id_token: jwt({ email: "a@example.test", ...auth(full) }) }),
  tokens({ id_token: jwt({ email: "é漢@example.test", account_id: "top", plan_type: "team" }) }),
  tokens({ id_token: jwt({ ...auth({ chatgpt_account_id: "only-id" }) }) }),
  tokens({ id_token: jwt({ ...auth({ chatgpt_account_id: "", chatgpt_plan_type: null }), account_id: "fallback" }) }),
  tokens({ id_token: jwt({}), access_token: jwt({ email: "from-access@example.test" }) }),
  tokens({ access_token: jwt({ preferred_username: "name" }) }),
  tokens({ access_token: jwt({ email: "", sub: "subject" }) }),
  tokens({ id_token: "not-a-jwt" }),
  tokens({ id_token: "a.b" }),
  tokens({ id_token: "a.%%%.c" }),
  tokens({ id_token: `a.${part(null)}.c` }),
  tokens({ id_token: `a.${part("text")}.c` }),
  tokens({ id_token: `a.${part({ email: "pad@example.test" })}==.c` }),
  tokens({ id_token: null, refresh_token: null }),
  tokens({ expires_in: undefined }),
  tokens({ expires_in: 0 }),
  tokens({ expires_in: "900" }),
  tokens({ expires_in: 0.5 }),
  tokens({ expires_in: -60 }),
];
const refused = [{}, { access_token: "" }, tokens({ expires_in: "soon" }), tokens({ expires_in: 1e20 })];

const input = { now, code: "code/+ é&=", redirectUri: `http://localhost:${codex.fixedPort}${codex.callbackPath}`, codeVerifier: "verifier-_~", answers: [...answers, ...refused] };
Date.now = () => now;
const RealDate = Date;
globalThis.Date = class extends RealDate { constructor(...args) { super(...(args.length ? args : [now])); } };
let form;
let tokenUrl;
globalThis.fetch = async (url, init) => {
  [tokenUrl, form] = [url, String(init.body)];
  return new Response(JSON.stringify(tokens()), { status: 200 });
};
await codex.exchangeToken(codex.config, input.code, input.redirectUri, input.codeVerifier);
const node = {
  url: codex.buildAuthUrl(codex.config, input.redirectUri, "STATE", "CHALLENGE"),
  tokenUrl,
  form,
  rows: answers.map((answer) => {
    const mapped = codex.mapTokens(answer);
    const expiresAt = mapped.expiresIn ? new Date(Date.now() + mapped.expiresIn * 1000).toISOString() : null;
    return { provider: "codex", authType: "oauth", ...mapped, expiresAt, testStatus: "active" };
  }),
};

const scratch = mkdtempSync(path.join(os.tmpdir(), "codex-signin-"));
const [inFile, outFile] = [path.join(scratch, "in.json"), path.join(scratch, "out.json")];
writeFileSync(inFile, JSON.stringify(input));
const probe = spawnSync("cargo", ["run", "--quiet", "--manifest-path", path.join(root, "rust/nr-auth/Cargo.toml"), "--example", "codex_signin_probe", "--", inFile, outFile], { encoding: "utf8" });
if (probe.status !== 0) {
  process.stderr.write(probe.stderr.slice(-4000));
  process.exit(2);
}
const rust = JSON.parse(readFileSync(outFile, "utf8"));
if (process.argv.includes("--selftest")) rust.rows[0].email = "other@example.test";
// State and challenge are random per sign-in; their form is checked here, their value replaced.
rust.url = rust.url.replace(/([?&]state=)[\w-]{43}(?=&|$)/, "$1STATE").replace(/([?&]code_challenge=)[\w-]{43}(?=&|$)/, "$1CHALLENGE");

// The repository does not store null and undefined fields.
const clean = (v) => (v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().filter((k) => v[k] != null).map((k) => [k, clean(v[k])])) : v);
const checks = [
  ["link", node.url, rust.url],
  ["token address", node.tokenUrl, rust.tokenUrl],
  ["exchange form", node.form, rust.form],
  ...node.rows.map((row, i) => [`account ${i}`, JSON.stringify(clean(row)), JSON.stringify(clean(rust.rows[i]))]),
  ...refused.map((_, i) => [`refused ${i}`, "string", typeof rust.rows[answers.length + i]?.refused]),
];
let passed = 0;
for (const [name, a, b] of checks) {
  if (a === b) passed += 1;
  else process.stdout.write(`RED ${name}\n  Node: ${a}\n  Rust: ${b}\n`);
}
process.stdout.write(`CODEX SIGN-IN ${passed === checks.length ? "PASS" : "FAIL"} ${passed}/${checks.length}\n`);
process.exit(passed === checks.length ? 0 : 1);
