// The dashboard built by ui/ (Vite) against the one Next.js built, in a real Chrome: the visible
// text, the API calls, the errors and a picture of every page, then moving between pages without a
// load. Both are served by the Rust server on copies of the same throwaway data; every address
// outside this machine is blocked.
// Usage: node rust/testkit/ui-compare.mjs OLD_PAGES NEW_PAGES [--only TEXT]
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const args = process.argv.slice(2);
const only = args.includes("--only") ? args[args.indexOf("--only") + 1] : "";
const [oldPages, newPages] = args.slice(0, 2).map((dir) => path.resolve(dir));
const scratch = mkdtempSync(path.join(os.tmpdir(), "ui-compare-"));
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const secrets = { INITIAL_PASSWORD: password, JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret() };
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
let passed = 0;
let failed = 0;
function check(name, good, detail = "") {
  if (good) { passed += 1; return; }
  failed += 1;
  console.log(`RED ${name}${detail ? `\n    ${detail}` : ""}`);
}

async function start(name, pages) {
  const data = path.join(scratch, name);
  mkdirSync(data, { recursive: true });
  const probe = net.createServer().listen(0, "127.0.0.1");
  await new Promise((done) => probe.once("listening", done));
  const { port } = probe.address();
  await new Promise((done) => probe.close(done));
  const child = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], {
    stdio: "ignore",
    env: { PATH: process.env.PATH, HOME: scratch, DATA_DIR: data, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off",
      NODE_ENV: "production", HOST: "127.0.0.1", PORT: String(port), NROUTER_DASHBOARD_DIR: pages, ...secrets },
  });
  const base = `http://127.0.0.1:${port}`;
  let up = false;
  for (let i = 0; i < 80 && !up; i += 1) {
    up = await fetch(`${base}/api/health`).then((answer) => answer.ok, () => false);
    if (!up) await pause(250);
  }
  if (!up) throw new Error(`${name}: the server did not start`);
  const stop = async () => {
    if (child.exitCode !== null) return;
    const gone = new Promise((done) => child.once("exit", done));
    child.kill("SIGTERM");
    await gone;
  };
  return { name, base, port, data, stop };
}

/** One account, one key, one combo and one custom provider, so that the lists are not empty. */
async function seed({ base }) {
  const json = { "content-type": "application/json" };
  const login = await fetch(`${base}/api/auth/login`, { method: "POST", headers: json, body: JSON.stringify({ password }) });
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const post = async (url, body) => {
    const answer = await fetch(base + url, { method: "POST", headers: { ...json, cookie }, body: JSON.stringify(body) });
    if (!answer.ok) throw new Error(`seed ${url}: ${answer.status} ${await answer.text()}`);
  };
  await post("/api/keys", { name: "compare" });
  await post("/api/combos", { name: "team", models: ["glm/glm-4.7", "openrouter/auto"] });
  await post("/api/providers", { provider: "glm", apiKey: "fake-key-of-this-test", name: "main" });
}

const servers = [];
let browser;
try {
  const first = await start("seed", newPages);
  servers.push(first);
  await seed(first);
  await first.stop();
  for (const name of ["old", "new"]) cpSync(first.data, path.join(scratch, name), { recursive: true });
  const old = await start("old", oldPages);
  const now = await start("new", newPages);
  servers.push(old, now);
  browser = await chromium.launch({ channel: "chrome", headless: true });

  const open = async ({ base }) => {
    const context = await browser.newContext({ viewport: { width: 1440, height: 1000 }, reducedMotion: "reduce", serviceWorkers: "block" });
    await context.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort());
    // Asked 2.5 s after a page load, so it falls into the comparison of a page or not; and the real
    // answer comes from npm.
    await context.route("**/api/version", (route) => route.fulfill({ json: { hasUpdate: false } }));
    const page = await context.newPage();
    const seen = { errors: [], calls: new Set(), outside: new Set() };
    page.on("pageerror", (error) => seen.errors.push(String(error.message)));
    page.on("console", (message) => {
      if (message.type() === "error" && !/Failed to load resource|ERR_FAILED/.test(message.text())) seen.errors.push(message.text());
    });
    page.on("request", (request) => {
      const url = new URL(request.url());
      if (/^(http|ws)/.test(url.protocol) && url.hostname !== "127.0.0.1") seen.outside.add(url.hostname);
      if (url.origin === base && url.pathname.startsWith("/api/") && url.pathname !== "/api/version") seen.calls.add(`${request.method()} ${url.pathname}`);
    });
    return { base, page, seen, context };
  };
  const login = async ({ base, page }) => {
    await page.goto(`${base}/login`);
    await page.locator('input[type="password"]').fill(password);
    await page.locator('input[type="password"]').press("Enter");
    await page.waitForURL(`${base}/dashboard`, { timeout: 15000 });
  };
  const settle = async (page) => {
    // Pages with a live stream never become idle: wait until the text stands still.
    let last = "";
    let same = 0;
    for (let i = 0; i < 40 && same < 5; i += 1) {
      await pause(200);
      const text = await page.locator("body").innerText();
      same = text === last && text.trim() ? same + 1 : 0;
      last = text;
    }
    return last;
  };
  const lines = (text, base) => text.replaceAll(new URL(base).host, "HOST").replaceAll(/\/(old|new)\/db\//g, "/DATA/db/").split("\n").map((line) => line.trim())
    .filter(Boolean).join("\n")
    // The two links the user removed, each with its icon.
    .replace("computer\n9Remote\nHOT\n", "").replace("translate\n9English\n", "").split("\n")
    .map((line) => (/^v\d+\.\d+\.\d+$/.test(line) ? "VERSION" : line))
    .map((line) => line.replace(/\b\d+ ?(ms|s|m|MB)\b/g, "N").replace(/\d{1,2}:\d{2}(:\d{2})?( [AP]M)?/g, "TIME"));

  const [before, after] = [await open(old), await open(now)];
  for (const side of [before, after]) await login(side);
  check("both sides sign in", true);

  const manifest = JSON.parse(readFileSync(path.join(newPages, "manifest.json"), "utf8"));
  const oldManifest = JSON.parse(readFileSync(path.join(oldPages, "manifest.json"), "utf8"));
  const listed = (value) => Object.keys(value.pages).filter((route) => route !== "/_not-found" && route !== "/_global-error");
  const missing = listed(oldManifest).filter((route) => !manifest.pages[route]);
  const added = listed(manifest).filter((route) => !oldManifest.pages[route]);
  check("every old address is there", missing.length === 0, missing.join(" "));
  check("no new address", added.length === 0, added.join(" "));

  // Every kind of page, and a few of the many pages that differ only in the provider.
  const media = listed(manifest).filter((route) => /^\/dashboard\/media-providers\/[^/]+\/[^/]+$/.test(route));
  const routes = [
    ...listed(manifest).filter((route) => !media.includes(route)),
    ...media.filter((_, at) => at % 12 === 0),
    ...["glm", "codex", "claude", "openrouter"].map((id) => `/dashboard/providers/${id}`),
    "/dashboard/usage?tab=details", "/dashboard/usage?tab=logs",
  ].filter((route) => route.includes(only));
  const pictures = path.join(scratch, "pictures");
  mkdirSync(pictures);
  for (const route of routes) {
    const result = [];
    for (const side of [before, after]) {
      side.seen.errors = [];
      side.seen.calls = new Set();
      await side.page.goto(side.base + route, { waitUntil: "load" });
      const text = await settle(side.page);
      const name = `${route.slice(1).replaceAll(/[/?=]/g, "_")}.${side === before ? "old" : "new"}.png`;
      await side.page.screenshot({ path: path.join(pictures, name) });
      result.push({ text: lines(text, side.base), calls: [...side.seen.calls].sort(), errors: [...side.seen.errors], url: side.page.url().slice(side.base.length) });
    }
    const [a, b] = result;
    const at = a.text.findIndex((line, i) => line !== b.text[i]);
    const place = at < 0 ? a.text.length : at;
    check(`${route}: text`, a.text.join("\n") === b.text.join("\n"),
      `line ${place}: old ${JSON.stringify(a.text.slice(place, place + 4))} new ${JSON.stringify(b.text.slice(place, place + 4))}`);
    const lost = a.calls.filter((call) => !b.calls.includes(call));
    const extra = b.calls.filter((call) => !a.calls.includes(call));
    check(`${route}: API calls`, !lost.length && !extra.length, `lost ${lost.join(", ")} | extra ${extra.join(", ")}`);
    const fresh = b.errors.filter((error) => !a.errors.includes(error));
    check(`${route}: no new error`, fresh.length === 0, fresh.join(" | ").slice(0, 400));
    check(`${route}: address`, a.url === b.url, `${a.url} / ${b.url}`);
  }

  // ---- the pictures, compared by a page of the browser: the share of points that differ visibly
  const eye = await (await browser.newContext()).newPage();
  const worst = [];
  for (const old of readdirSync(pictures).filter((name) => name.endsWith(".old.png"))) {
    const both = [old, old.replace(".old.", ".new.")].map((name) => `data:image/png;base64,${readFileSync(path.join(pictures, name)).toString("base64")}`);
    const share = await eye.evaluate(async (urls) => {
      const [a, b] = await Promise.all(urls.map(async (url) => {
        const image = new Image();
        image.src = url;
        await image.decode();
        const canvas = new OffscreenCanvas(image.width, image.height);
        const context = canvas.getContext("2d");
        context.drawImage(image, 0, 0);
        return context.getImageData(0, 0, image.width, image.height).data;
      }));
      if (a.length !== b.length) return 100;
      let count = 0;
      for (let i = 0; i < a.length; i += 4) {
        if (Math.max(Math.abs(a[i] - b[i]), Math.abs(a[i + 1] - b[i + 1]), Math.abs(a[i + 2] - b[i + 2])) > 24) count += 1;
      }
      return (400 * count) / a.length;
    }, both);
    worst.push([share, old.replace(".old.png", "")]);
  }
  worst.sort((a, b) => b[0] - a[0]);
  console.log(`Pictures equal: ${worst.filter(([share]) => share === 0).length} of ${worst.length}; most different: ${worst.slice(0, 8).map(([share, name]) => `${name} ${share.toFixed(2)}%`).join(", ")}`);

  if (!only) {
    // ---- moving without a page load
    const { page, base, seen } = after;
    seen.errors = [];
    await page.goto(`${base}/dashboard`);
    await settle(page);
    await page.evaluate(() => { window.stayed = true; });
    const links = await page.locator("nav a[href^='/dashboard']").evaluateAll((all) => [...new Set(all.map((a) => a.getAttribute("href")))]);
    check("the sidebar has links", links.length > 8, links.join(" "));
    for (const href of links) {
      await page.locator(`nav a[href='${href}']`).first().click();
      await page.waitForURL(base + href, { timeout: 5000 });
      await settle(page);
      check(`click ${href} stays in the page`, await page.evaluate(() => window.stayed === true));
      const active = await page.locator("nav a[aria-current='page']").first().getAttribute("href").catch(() => null);
      check(`click ${href} marks the link`, active === href, String(active));
    }
    await page.goBack();
    await pause(800);
    check("back shows the page before", page.url() === base + links.at(-2) && await page.evaluate(() => window.stayed === true), page.url());
    check("no error while moving", seen.errors.length === 0, seen.errors.join(" | ").slice(0, 400));
    check("the two links are gone", !/9Remote|9English/.test(await page.locator("body").innerText()));

    const lost = await page.goto(`${base}/dashboard/no-such-page`);
    check("an unknown page is a 404", lost.status() === 404 && /could not be found/.test(await settle(page)));
    await page.goto(`${base}/`);
    await page.waitForURL(`${base}/dashboard`);
    check("/ opens the dashboard", true);

    // ---- a session that ended
    await page.goto(`${base}/dashboard/combos`);
    await settle(page);
    await after.context.clearCookies();
    await page.locator("nav a[href='/dashboard/providers']").first().click();
    await page.waitForURL(`${base}/login**`, { timeout: 8000 }).catch(() => {});
    check("an ended session leads to the login", new URL(page.url()).pathname === "/login", page.url());
  }
  // Analytics used to load once the browser was idle: give such a thing the time to show itself.
  await after.page.goto(`${after.base}/login`);
  await pause(6000);
  // The code editor of the translator page (src/shared/constants/monaco.js).
  const outside = [...after.seen.outside].filter((host) => host !== "cdn.jsdelivr.net");
  check("the dashboard contacts no other site by itself", outside.length === 0, outside.join(" "));
  console.log(`Other sites the old pages contact: ${[...before.seen.outside].join(" ") || "none"}`);
  console.log(`Pictures: ${pictures}`);
} catch (error) {
  failed += 1;
  console.log(`BROKEN ${error.stack}`);
} finally {
  await browser?.close();
  for (const server of servers) await server.stop();
}
writeFileSync(path.join(scratch, "result.txt"), `${passed}/${passed + failed}\n`);
console.log(`UI COMPARE ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
