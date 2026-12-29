// The quota page left open for ten minutes, in a real Chrome with a clock that is moved by hand: a
// refresh that skips Claude (it is asked every tenth time only) must leave its quota on the screen.
// The server runs on throwaway data, and the accounts and their quota are made up here.
// Usage: node rust/testkit/quota-refresh-check.mjs PAGES
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
if (!process.argv[2]) throw new Error("Usage: node rust/testkit/quota-refresh-check.mjs PAGES");
const pages = path.resolve(process.argv[2]);
const scratch = mkdtempSync(path.join(os.tmpdir(), "quota-refresh-"));
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
let failed = 0;
let passed = 0;
function check(name, good, detail) {
  if (good) passed += 1;
  else failed += 1;
  console.log(`${good ? "ok " : "RED"} ${name}: ${detail}`);
}

const probe = net.createServer().listen(0, "127.0.0.1");
await new Promise((done) => probe.once("listening", done));
const { port } = probe.address();
await new Promise((done) => probe.close(done));
const base = `http://127.0.0.1:${port}`;
const server = spawn(path.join(root, "rust/app/target/debug/rouster9"), [], {
  stdio: "ignore",
  env: { PATH: process.env.PATH, HOME: scratch, DATA_DIR: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off",
    NODE_ENV: "production", HOST: "127.0.0.1", PORT: String(port), NROUTER_DASHBOARD_DIR: pages,
    INITIAL_PASSWORD: password, JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret() },
});

let browser;
try {
  let up = false;
  for (let i = 0; i < 80 && !up; i += 1) {
    up = await fetch(`${base}/api/health`).then((answer) => answer.ok, () => false);
    if (!up) await pause(250);
  }
  if (!up) throw new Error("the server did not start");

  browser = await chromium.launch({ channel: "chrome", headless: true });
  const context = await browser.newContext({ serviceWorkers: "block" });
  const calls = { claude: 0, codex: 0 };
  await context.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort());
  await context.route("**/api/version", (route) => route.fulfill({ json: { hasUpdate: false } }));
  await context.route("**/api/providers/client?**", (route) => route.fulfill({ json: {
    connections: ["claude", "codex"].map((provider) => ({ id: `${provider}-1`, provider, name: `${provider} account`, authType: "oauth", isActive: true })),
    providerOptions: ["claude", "codex"],
    pagination: { page: 1, pageSize: 20, total: 2, totalPages: 1 },
    totals: { eligibleConnections: 2, providerFilteredConnections: 2 },
  } }));
  await context.route(/\/api\/usage\/(claude|codex)-1(\?|$)/, (route) => {
    const provider = route.request().url().includes("claude-1") ? "claude" : "codex";
    calls[provider] += 1;
    const quota = { used: 40, total: 100, remaining: 60, remainingPercentage: 60, resetAt: null, unlimited: false };
    return route.fulfill({ json: { plan: provider, quotas: provider === "claude" ? { "session (5h)": quota } : { session: quota } } });
  });

  const page = await context.newPage();
  await page.goto(`${base}/login`);
  await page.locator('input[type="password"]').fill(password);
  await page.locator('input[type="password"]').press("Enter");
  await page.waitForURL(`${base}/dashboard`, { timeout: 15000 });
  await page.clock.install();
  await page.goto(`${base}/dashboard/quota`);
  await page.getByText("claude account").first().waitFor({ timeout: 15000 });
  const spinners = () => page.locator(".animate-spin", { hasText: "progress_activity" }).count();
  await pause(1500);
  check("opened", await spinners() === 0 && calls.claude === 1, `${await spinners()} loading, Claude asked ${calls.claude}x`);
  for (let minute = 1; minute <= 10; minute += 1) {
    const codex = calls.codex;
    await page.clock.runFor(60_500);
    await pause(700);
    const loading = await spinners();
    const asked = minute === 10 ? 2 : 1;
    check(`refresh ${minute}`, loading === 0 && calls.claude === asked && calls.codex === codex + 1,
      `${loading} loading, Claude asked ${calls.claude}x, Codex ${calls.codex}x`);
  }
} catch (error) {
  failed += 1;
  console.log(`BROKEN ${error.stack}`);
} finally {
  await browser?.close();
  if (server.exitCode === null) {
    const gone = new Promise((done) => server.once("exit", done));
    server.kill("SIGTERM");
    await gone;
  }
}
console.log(`QUOTA REFRESH ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
