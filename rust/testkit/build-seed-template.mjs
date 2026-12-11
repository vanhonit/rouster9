// Build a sanitized SQLite seed template from the isolated original.
import { cp, mkdir, rm } from "node:fs/promises";
import { execFileSync, spawn } from "node:child_process";

const root = "/Users/honnguyen/Workspace/9router";
const node = "/Users/honnguyen/.nvm/versions/node/v24.19.0/bin/node";
const base = "http://127.0.0.1:20231";
const scratch = `${root}/rust/testkit/.scratch`;
const run = `${scratch}/run`;
const target = `${scratch}/seed-template`;
const password = "TEST-PASSWORD-ONLY";

function api(path, options = {}) {
  return fetch(base + path, {
    ...options,
    headers: { "content-type": "application/json", ...(options.headers || {}) },
  }).then(async response => ({ response, body: await response.json() }));
}

await rm(target, { recursive: true, force: true });
await mkdir(scratch, { recursive: true });
const mock = spawn(node, [`${root}/rust/testkit/mock-upstream.mjs`], {
  detached: true,
  stdio: "ignore",
});
mock.unref();
try {
  execFileSync(`${root}/rust/testkit/run-original.sh`, ["start"], { stdio: "inherit" });
  execFileSync(node, [`${root}/rust/testkit/seed.mjs`], {
    env: { ...process.env, BASE_URL: base, INITIAL_PASSWORD: password, SCRATCH_DIR: run },
    stdio: "inherit",
  });
  const login = await api("/api/auth/login", {
    method: "POST",
    body: JSON.stringify({ password }),
  });
  const cookie = login.response.headers.get("set-cookie")?.split(";")[0] || "";
  await api("/api/settings", {
    method: "PATCH",
    headers: { cookie },
    body: JSON.stringify({ requireApiKey: false }),
  });
  const keys = await api("/api/keys", { headers: { cookie } });
  for (const key of keys.body.keys || []) {
    if (key.id) {
      await fetch(`${base}/api/keys/${encodeURIComponent(key.id)}`, {
        method: "DELETE", headers: { cookie },
      });
    }
  }
  await cp(`${run}/data`, target, { recursive: true });
} finally {
  execFileSync(`${root}/rust/testkit/run-original.sh`, ["stop"], { stdio: "inherit" });
  mock.kill("SIGTERM");
}
console.log(`seed template: ${target}`);
