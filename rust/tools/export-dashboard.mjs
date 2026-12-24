// Collects the built dashboard into one folder the standalone Rust server can serve. No UI code is
// changed: the pages are what `next build` made. The few pages that Next renders per request are
// asked once from the built server, which runs on throwaway data and stops again.
// Usage: node rust/tools/export-dashboard.mjs BUILD_DIR OUTPUT_DIR      (BUILD_DIR: .next)
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, writeFileSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const [buildDir, output] = process.argv.slice(2).map((dir) => path.resolve(dir));
if (!buildDir || !output) {
  console.error("Usage: node rust/tools/export-dashboard.mjs BUILD_DIR OUTPUT_DIR");
  process.exit(2);
}
if (existsSync(output)) {
  console.error(`${output} exists; choose a new folder`);
  process.exit(2);
}
const read = (file) => readFileSync(path.join(buildDir, file), "utf8");
const work = `${output}.partial-${process.pid}`;
mkdirSync(path.join(work, "pages"), { recursive: true });
/** Stands for the changing part of an address; Rust puts the real one in its place. */
const PARAM = "nrparamplaceholder";
const manifest = { buildId: read("BUILD_ID").trim(), param: PARAM, pages: {}, templates: [] };
let files = 0;
const save = (text) => {
  const name = `pages/${files}`;
  files += 1;
  writeFileSync(path.join(work, name), text);
  return name;
};

// ---- the prerendered pages
const appDir = path.join(buildDir, "server/app");
for (const route of Object.keys(JSON.parse(read("prerender-manifest.json")).routes).sort()) {
  const file = path.join(appDir, route === "/" ? "index" : route);
  if (route === "/" || !existsSync(`${file}.html`)) continue;
  const page = { html: save(readFileSync(`${file}.html`)), rsc: save(readFileSync(`${file}.rsc`)), segments: {} };
  const segments = `${file}.segments`;
  for (const name of existsSync(segments) ? readdirSync(segments, { recursive: true }) : []) {
    if (!name.endsWith(".segment.rsc")) continue;
    const key = `/${name.slice(0, -".segment.rsc".length).split(path.sep).join("/")}`;
    page.segments[key] = save(readFileSync(path.join(segments, name)));
  }
  manifest.pages[route] = page;
}

// ---- the pages rendered per request
const load = async (file) => import(pathToFileURL(path.join(root, file)).href);
const { AI_PROVIDERS, MEDIA_PROVIDER_KINDS } = await load("src/shared/constants/providers.js");
const { CLI_TOOLS } = await load("src/shared/constants/cliTools.js");
const kinds = MEDIA_PROVIDER_KINDS.map((kind) => kind.id);
const exact = [
  "/dashboard/console-log",
  ...Object.keys(CLI_TOOLS).map((id) => `/dashboard/cli-tools/${id}`),
  ...kinds.map((kind) => `/dashboard/media-providers/${kind}`),
  ...Object.values(AI_PROVIDERS).flatMap((provider) => (provider.serviceKinds ?? ["llm"])
    .filter((kind) => kinds.includes(kind))
    .map((kind) => `/dashboard/media-providers/${kind}/${provider.id}`)),
].filter((route) => !manifest.pages[route]);
const templates = [
  ["/dashboard/providers/", ""],
  ["/dashboard/media-providers/combo/", ""],
  ["/dashboard/media-providers/embedding/", "custom-embedding-"],
];

const sandbox = mkdtempSync(path.join(os.tmpdir(), "dashboard-export-"));
for (const dir of ["home", "data"]) mkdirSync(path.join(sandbox, dir));
const probe = net.createServer().listen(0, "127.0.0.1");
await new Promise((done) => probe.once("listening", done));
const { port } = probe.address();
await new Promise((done) => probe.close(done));
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const server = spawn(process.execPath, [path.join(buildDir, "standalone/server.js")], {
  cwd: path.join(buildDir, "standalone"),
  stdio: "ignore",
  env: {
    PATH: process.env.PATH, HOME: path.join(sandbox, "home"), DATA_DIR: path.join(sandbox, "data"), NODE_ENV: "production",
    HOSTNAME: "127.0.0.1", PORT: String(port), INITIAL_PASSWORD: password, JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(),
  },
});
const base = `http://127.0.0.1:${port}`;
try {
  let up = false;
  for (let i = 0; i < 120 && !up; i += 1) {
    up = await fetch(`${base}/api/health`).then((answer) => answer.ok, () => false);
    if (!up) await new Promise((done) => setTimeout(done, 250));
  }
  if (!up) throw new Error("the built server did not start");
  const login = await fetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login: ${login.status}`);
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const ask = async (route) => {
    const page = {};
    for (const [kind, headers] of [["html", {}], ["rsc", { RSC: "1" }]]) {
      const get = (url) => fetch(url, { headers: { cookie, ...headers }, redirect: "manual" });
      let answer = await get(base + route);
      // Next sends a data request without its `_rsc` parameter to the same page with it.
      if (kind === "rsc" && answer.status === 307) {
        const target = new URL(answer.headers.get("location"), base + route);
        if (target.pathname !== route || !target.searchParams.has("_rsc")) throw new Error(`${route}: sent to ${target.pathname}`);
        answer = await get(`${base}${target.pathname}${target.search}`);
      }
      if (answer.status !== 200) throw new Error(`${route} (${kind}): ${answer.status}`);
      page[kind] = save(await answer.text());
    }
    return page;
  };
  for (const route of new Set(exact)) manifest.pages[route] = { ...(await ask(route)), segments: {} };
  for (const [prefix, id] of templates) {
    manifest.templates.push({ prefix: prefix + id, ...(await ask(`${prefix}${id}${PARAM}`)) });
  }
} finally {
  server.kill("SIGTERM");
}

manifest.notFound = save(readFileSync(path.join(appDir, "_not-found.html")));
cpSync(path.join(buildDir, "static"), path.join(work, "assets/_next/static"), { recursive: true });
cpSync(path.join(root, "public"), path.join(work, "assets"), { recursive: true });
// Next's metadata route is emitted as a body, not an HTML page or public asset.
const webmanifest = path.join(appDir, "manifest.webmanifest.body");
if (existsSync(webmanifest)) {
  cpSync(webmanifest, path.join(work, "assets/manifest.webmanifest"));
}
writeFileSync(path.join(work, "manifest.json"), JSON.stringify(manifest));
renameSync(work, output);
console.log(`Dashboard saved in ${output}: ${Object.keys(manifest.pages).length} pages, ${manifest.templates.length} templates`);
