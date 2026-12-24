// The outbound proxy of the settings page, against a proxy and a provider on this machine: requests
// take the proxy, and when it is down or its address is wrong the provider is not asked directly.
// Usage: node --no-warnings rust/testkit/proxy-check.mjs
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "proxy-check-"));
const port = 20454;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const lan = Object.values(os.networkInterfaces()).flat().find((one) => one.family === "IPv4" && !one.internal)?.address;
if (!lan) { console.log("PROXY SKIPPED: this machine has no address other than loopback"); process.exit(2); }
let bad = 0;
const check = (name, want, got) => { const ok = JSON.stringify(want) === JSON.stringify(got); bad += ok ? 0 : 1; console.log(`${ok ? "ok " : "RED"} ${name}${ok ? "" : ` want ${JSON.stringify(want)} got ${JSON.stringify(got)}`}`); };
const listen = async (server, host) => { server.listen(0, host); await new Promise((done) => server.once("listening", done)); return server.address().port; };

const direct = [];
const completion = JSON.stringify({ id: "c", object: "chat.completion", created: 1, model: "m", choices: [{ index: 0, message: { role: "assistant", content: "hi" }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } });
const provider = http.createServer((request, answer) => { direct.push(request.url); request.resume().on("end", () => answer.writeHead(200, { "content-type": "application/json" }).end(completion)); });
const providerPort = await listen(provider, lan);
const seen = [];
const proxy = http.createServer((request, answer) => {
  seen.push([request.method, request.url, request.headers["proxy-authorization"] ?? null]);
  request.resume().on("end", () => answer.writeHead(200, { "content-type": "application/json" }).end(request.url.endsWith("/models") ? '{"data":[{"id":"m"}]}' : completion));
}).on("connect", (request, socket) => { seen.push(["CONNECT", request.url, request.headers["proxy-authorization"] ?? null]); socket.end("HTTP/1.1 502 No\r\n\r\n"); });
const proxyPort = await listen(proxy, "127.0.0.1");
const proxyUrl = `http://user:pa%20ss@127.0.0.1:${proxyPort}`;
const login = `Basic ${Buffer.from("user:pa ss").toString("base64")}`;

const env = { PATH: process.env.PATH, HOME: scratch, DATA_DIR: path.join(scratch, "data"), NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", HOST: "127.0.0.1", PORT: String(port), INITIAL_PASSWORD: password, JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), NPM_REGISTRY_URL: "http://registry.invalid/x" };
let server;
let cookie;
const start = async () => {
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  for (let i = 0; i < 80; i += 1) { if (await fetch(`${base}/api/health`).then((a) => a.ok, () => false)) break; await new Promise((done) => setTimeout(done, 250)); }
  const answer = await fetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  cookie = answer.headers.get("set-cookie").split(";")[0];
};
const stop = () => new Promise((done) => { server.once("exit", done); server.kill("SIGTERM"); });
const ask = async (method, url, body, headers = {}) => {
  const answer = await fetch(base + url, { method, headers: { cookie, "content-type": "application/json", ...headers }, body: body && JSON.stringify(body) });
  return [answer.status, await answer.json()];
};
try {
  await start();
  const { key } = (await ask("POST", "/api/keys", { name: "t" }))[1];
  const add = async (prefix, baseUrl) => {
    const { node } = (await ask("POST", "/api/provider-nodes", { name: prefix, prefix, apiType: "chat", baseUrl }))[1];
    return (await ask("POST", "/api/providers", { provider: node.id, apiKey: "fake", name: prefix }))[1].connection.id;
  };
  const near = await add("near", `http://${lan}:${providerPort}/v1`);
  await add("far", "http://provider.invalid/v1");
  await add("safe", "https://provider.invalid/v1");
  const chat = async (prefix) => (await ask("POST", "/v1/chat/completions", { model: `${prefix}/m`, stream: false, messages: [{ role: "user", content: "hi" }] }, { authorization: `Bearer ${key}` }))[0];
  const settings = async (body) => (await ask("PATCH", "/api/settings", body))[0];
  /** The provider's own requests and the proxy's, since the last call. */
  const traffic = () => [direct.splice(0), seen.splice(0)];

  check("no proxy: direct", [200, [["/v1/chat/completions"], []]], [await chat("near"), traffic()]);
  check("a switch without an address changes nothing", [200, 200, [["/v1/chat/completions"], []]], [await settings({ outboundProxyEnabled: true }), await chat("near"), traffic()]);
  check("proxy on", 200, await settings({ outboundProxyEnabled: true, outboundProxyUrl: proxyUrl }));
  check("chat takes the proxy, with its login", [200, [[], [["POST", `http://${lan}:${providerPort}/v1/chat/completions`, login]]]], [await chat("near"), traffic()]);
  check("names are looked up by the proxy", [200, [[], [["POST", "http://provider.invalid/v1/chat/completions", login]]]], [await chat("far"), traffic()]);
  await chat("safe");
  check("https goes through a tunnel", [true, "provider.invalid:443", 0], ((all) => [all[1].every(([method]) => method === "CONNECT"), all[1][0]?.[1], all[0].length])(traffic()));
  await ask("POST", `/api/providers/${near}/test`);
  await ask("GET", `/api/providers/${near}/models`);
  await ask("GET", "/api/version");
  await fetch(`${base}/v1/models`, { headers: { authorization: `Bearer ${key}` } });
  const others = traffic();
  check("tests and lists take the proxy, and npm is not asked for a version", [0, true, false], [others[0].length, others[1].filter(([, url]) => url.endsWith("/v1/models")).length >= 2, others[1].some(([, url]) => /registry\.(invalid|npmjs)/.test(url))]);
  check("a model test reaches this server itself", true, (await ask("POST", "/api/models/test", { model: "near/m" }))[1].ok);
  traffic();
  await settings({ outboundNoProxy: lan });
  check("an exception goes directly", [200, [["/v1/chat/completions"], []]], [await chat("near"), traffic()]);
  await settings({ outboundNoProxy: "" });
  await stop();
  await start();
  check("the proxy is still on after a restart", [200, [[], [["POST", `http://${lan}:${providerPort}/v1/chat/completions`, login]]]], [await chat("near"), traffic()]);

  const good = await ask("POST", "/api/settings/proxy-test", { proxyUrl, testUrl: "http://site.invalid/" });
  check("proxy test", [200, true, 200, [["HEAD", "http://site.invalid/", login]]], [good[0], good[1].ok, good[1].status, traffic()[1]]);
  for (const [name, body, status] of [["no address", {}, 400], ["not an address", { proxyUrl: "127.0.0.1:1" }, 400], ["socks", { proxyUrl: "socks5://127.0.0.1:1" }, 400], ["a file", { proxyUrl, testUrl: "file:///etc/passwd" }, 400], ["a dead proxy", { proxyUrl: "http://127.0.0.1:1", testUrl: "http://site.invalid/" }, 500]]) {
    const [got, body2] = await ask("POST", "/api/settings/proxy-test", body);
    check(`proxy test with ${name}`, [status, false, "string"], [got, body2.ok, typeof body2.error]);
  }
  check("private targets from another machine", 400, (await ask("POST", "/api/settings/proxy-test", { proxyUrl, testUrl: "http://site.invalid/" }, { "x-forwarded-for": "203.0.113.7" }))[0]);
  check("a wrong address is not saved", 400, await settings({ outboundProxyUrl: "socks5://127.0.0.1:1" }));
  traffic();

  await settings({ outboundProxyUrl: "http://127.0.0.1:1" });
  const dead = await chat("near");
  check("a dead proxy: the chat fails and nothing goes out directly", [true, [[], []]], [dead >= 400, traffic()]);
  await ask("POST", `/api/providers/${near}/test`);
  await ask("GET", `/api/providers/${near}/models`);
  await fetch(`${base}/v1/models`, { headers: { authorization: `Bearer ${key}` } });
  check("nor do tests and lists", [[], []], traffic());
  await settings({ outboundProxyEnabled: false });
  await ask("POST", "/api/models/availability", { action: "clearCooldown", provider: "none", model: "m" });
  await ask("PUT", `/api/providers/${near}`, { isActive: true, testStatus: "active" });
  await ask("POST", `/api/providers/${near}/test`);
  check("proxy off: direct again", [["/v1/models"], []], traffic());
} catch (error) {
  bad += 1;
  console.log(`BROKEN ${error.stack}`);
} finally {
  server?.kill("SIGKILL");
  provider.close();
  proxy.close();
}
console.log(`PROXY ${bad ? "FAIL" : "PASS"}`);
process.exit(bad ? 1 : 0);
