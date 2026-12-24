// Every page of an exported dashboard as a browser would load it from the standalone Rust server:
// the page, its data, and each script, style, font and preloaded file it names, with the address
// encoded by the URL rules. Throwaway data; no provider is contacted.
// Usage (after `cargo build` in rust/app): node rust/testkit/dashboard-pages.mjs [DASHBOARD_DIR]
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const pages = path.resolve(process.argv[2] ?? path.join(root, "rust/app/target/dashboard"));
const scratch = mkdtempSync(path.join(os.tmpdir(), "dashboard-pages-"));
const port = 20449;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], {
  stdio: "ignore",
  env: { PATH: process.env.PATH, HOME: scratch, DATA_DIR: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", HOST: "127.0.0.1", PORT: String(port),
    NROUTER_DASHBOARD_DIR: pages, INITIAL_PASSWORD: password, JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret() },
});
let bad = 0;
const report = (text) => { bad += 1; if (bad <= 20) console.log(`RED ${text}`); };
const files = new Map();
let count = 0;
try {
  for (let i = 0; i < 80; i += 1) {
    if (await fetch(`${base}/api/health`).then((answer) => answer.ok, () => false)) break;
    await new Promise((done) => setTimeout(done, 250));
  }
  const login = await fetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login ${login.status}`);
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const manifest = JSON.parse(readFileSync(path.join(pages, "manifest.json"), "utf8"));
  const samples = manifest.templates.flatMap(({ prefix }) => (prefix === "/dashboard/providers/" ? ["codex", "glm", "openrouter", "openai-compatible-chat-1a"] : ["1a2b"]).map((id) => prefix + id));
  for (const page of [...Object.keys(manifest.pages), ...samples]) {
    for (const headers of [{ cookie }, { cookie, rsc: "1" }]) {
      const answer = await fetch(base + page, { headers, redirect: "manual" });
      const text = await answer.text();
      count += 1;
      if (answer.status !== 200) report(`${page}: ${answer.status}`);
      if (text.includes(manifest.param)) report(`${page}: the placeholder is still in it`);
      for (const [name] of text.matchAll(/(?:\/_next\/)?static\/(?:chunks|css|media)\/[^"'\\\s?]+/g)) {
        files.set(name.startsWith("/") ? name : `/_next/${name}`, page);
      }
    }
  }
  for (const [name, page] of files) {
    const answer = await fetch(new URL(name, base));
    const type = answer.headers.get("content-type") ?? "";
    await answer.arrayBuffer();
    if (answer.status !== 200 || type.startsWith("text/html")) report(`${name} (${page}): ${answer.status}`);
    if (name.includes("%5B")) continue;
    const encoded = name.replaceAll("[", "%5B").replaceAll("]", "%5D");
    if (encoded !== name && (await fetch(base + encoded)).status !== 200) report(`${encoded} (${page})`);
  }
} catch (error) {
  report(error.stack);
} finally {
  server.kill("SIGKILL");
}
console.log(`PAGES ${bad ? "FAIL" : "PASS"}: ${count} answers, ${files.size} files, ${bad} bad`);
process.exit(bad ? 1 : 0);
