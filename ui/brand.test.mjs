// Tests for the build-time rename to Rouster9 (ui/brand.mjs). Run with: node --test ui/brand.test.mjs
// No dependencies: reads the real src/ and public/ files and checks the rules against them.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { NEW_NAME, renames, SPECIALS, applySpecials, transformSource, renameI18nText } from "./brand.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..");
const read = (rel) => readFileSync(path.join(root, rel), "utf8");

test("prose shapes are renamed", () => {
  const cases = [
    ["9Router", "Rouster9"],
    ["9router", "Rouster9"],
    ["9Router - AI Infrastructure Management", "Rouster9 - AI Infrastructure Management"],
    ["Update 9Router", "Update Rouster9"],
    ["Support 9Router", "Support Rouster9"],
    ["9Router's optimization layer", "Rouster9's optimization layer"],
    ["Deployed if 9router is on a remote server.", "Deployed if Rouster9 is on a remote server."],
    ["© 2025 9Router. All rights reserved.", "© 2025 Rouster9. All rights reserved."],
    ["9Router Base URL", "Rouster9 Base URL"],
    ["use 9Router — no install needed", "use Rouster9 — no install needed"],
    ["Intercept CLI tool traffic and route through 9Router", "Intercept CLI tool traffic and route through Rouster9"],
    ["search for 9ROUTER here", "search for Rouster9 here"],
  ];
  for (const [from, to] of cases) assert.equal(renames(from), to, from);
});

test("JSX text, attributes and sentences are renamed", () => {
  assert.equal(renames('<h1 className="bold">9Router</h1>'), '<h1 className="bold">Rouster9</h1>');
  assert.equal(renames('aria-label="Support 9Router"'), 'aria-label="Support Rouster9"');
  assert.equal(renames('title="Open 9Router"'), 'title="Open Rouster9"');
  assert.equal(renames(">9Router</span>"), ">Rouster9</span>");
  // A string that starts with the name followed by a space.
  assert.equal(renames('"9Router writes a marker"'), '"Rouster9 writes a marker"');
  // The new name itself is left alone (the pass is idempotent).
  assert.equal(renames("Rouster9 and Rouster9's"), "Rouster9 and Rouster9's");
  // A quoted value that is exactly the name stays under the general rule (it shields config
  // values); the special list renames the visible ones, alt="9Router" and the manifest short name.
  assert.equal(renames('alt="9Router"'), 'alt="9Router"');
  const manifest = transformSource("src/app/manifest.js", read("src/app/manifest.js"));
  assert.ok(manifest.includes("name: 'Rouster9 - AI Infrastructure Management'"));
  assert.ok(manifest.includes("short_name: 'Rouster9'"));
});

test("identifiers and functional values keep the old name", () => {
  const kept = [
    "has9Router", "is9RouterStt", "stt9Router", "_9routerCompactRestore",
    "__9routerMcpBridges", "sk_9router", "sk_9router (default)", "JCODE_9ROUTER_API_KEY",
    "custom:9Router", "custom:9Router-0", "x-9router-compact-model", "urn:9router:sp",
    "9router.locale", "9router.cliToolEndpointPresets", "9router:endpoint-presets-changed",
    "9router.cliToolApiKeyPresets", "9router:api-key-presets-changed",
    "9router/model", "9router/claude-3", "providers.9router", "model_providers.9router",
    "provider-9router.env",
    "--provider-profile 9router", "/model 9router", "npx 9router",
    "npm i -g 9router", "npm i -g 9router@latest --prefer-online",
    "decolua/9router", "https://9router.com/api/donate", "https://github.com/decolua/9router",
    "~/.9router/db/data.sqlite", "application/o/9router/", 'placeholder="9router-dashboard"',
    "9router-prev-default", "9router-root-ca.crt", "9router-mitm-pwd", "9router-relay",
  ];
  for (const text of kept) assert.equal(renames(text), text, text);
});

test("exactly quoted values and code display stay", () => {
  assert.equal(renames('model_provider = "9router"'), 'model_provider = "9router"');
  assert.equal(renames('const MODEL_SLOT = "9router";'), 'const MODEL_SLOT = "9router";');
  assert.equal(renames("if (e.name === '9Router') return;"), "if (e.name === '9Router') return;");
  assert.equal(renames('_managedBy: "9router"'), '_managedBy: "9router"');
  assert.equal(renames('getSkillRawUrl("9router")'), 'getSkillRawUrl("9router")');
  assert.equal(renames('id: "9router-chat",'), 'id: "9router-chat",');
  // The CLI command shown in <code> in the update panel.
  assert.equal(renames('>9router</code> again after install.'), '>9router</code> again after install.');
});

test("generated CLI tool config snippets keep name, provider and comment lines", () => {
  const kept = [
    "# 9Router Configuration for Codex CLI",
    'name = "9Router"',
    'name = "9Router ${type.id}"',
    "[model_providers.9router]",
    "[model_providers.9router.http_headers]",
    "[[providers.9router.models]]",
    "# Forge config — managed by 9Router",
    "# CodeWhale config — managed by 9Router",
    // The YAML provider line of the Oh My Pi snippet (indent + colon).
    "providers:\\n  9router:\\n    baseUrl: x",
    // The third-party VS Code extension.
    "9Router for Github Copilot", "hotrungnhan.9router-for-github-copilot",
    "9Router: Configure Server", "via 9Router extension", "check the 9Router models to use.",
    "[model.9router]",
  ];
  for (const text of kept) assert.equal(renames(text), text, text);
});

test("mixed lines: prose renames around kept config values", () => {
  assert.equal(
    renames("9Router writes a [model.9router] custom model and sets it as the default."),
    "Rouster9 writes a [model.9router] custom model and sets it as the default.",
  );
  assert.equal(
    renames("9Router is configured under providers.9router as an OpenAI-compatible endpoint."),
    "Rouster9 is configured under providers.9router as an OpenAI-compatible endpoint.",
  );
  assert.equal(
    renames('description = "Routed via 9Router gateway"'),
    'description = "Routed via Rouster9 gateway"',
  );
  assert.equal(
    renames("Configure 9router as an OpenAI-compatible provider."),
    "Configure Rouster9 as an OpenAI-compatible provider.",
  );
});

test("every special entry occurs in its real file exactly count times", () => {
  for (const entry of SPECIALS) {
    const n = read(entry.file).split(entry.from).length - 1;
    assert.equal(n, entry.count, `${entry.file}: ${JSON.stringify(entry.from)}`);
  }
});

test("special entries cover the required texts", () => {
  const has = (file, part) => SPECIALS.some((e) => e.file.endsWith(file) && e.from.includes(part));
  assert.ok(has("usage/components/ProviderTopology.js", 'alt="9Router"'));
  assert.ok(has("usage/components/ProviderTopology.js", "9Router\n"));
  assert.ok(has("shared/constants/config.js", 'name: "9Router Proxy"'));
  assert.ok(has("dashboard/profile/page.js", "9router-backup-"));
  assert.ok(has("dashboard/profile/page.js", "9router-sp-metadata.xml"));
  assert.ok(has("app/login/page.js", "Forgot password?"));
});

test("applySpecials fails loudly when a text is missing or changed", () => {
  const entries = [{ file: "src/example.js", from: "expected text", to: "new text", count: 1 }];
  assert.match(applySpecials("/repo/src/example.js", "has expected text here", entries), /new text/);
  assert.throws(() => applySpecials("/repo/src/example.js", "nothing here", entries), /src\/example\.js/);
  assert.throws(
    () => applySpecials("/repo/src/example.js", "expected text and expected text", entries),
    /expected 1.*found 2/s,
  );
});

test("transformSource renames the real special files end to end", () => {
  const login = transformSource("src/app/login/page.js", read("src/app/login/page.js"));
  assert.ok(login.includes("Forgot password? The README explains how to reset it."));
  assert.ok(!login.includes("CLI on the host"));
  assert.ok(login.includes("<h1") && login.includes(">Rouster9</h1>"));

  const config = transformSource("src/shared/constants/config.js", read("src/shared/constants/config.js"));
  assert.ok(config.includes('name: "Rouster9"'));
  assert.ok(!config.includes("9Router Proxy"));
  assert.ok(config.includes('npmPackageName: "9router"'));

  const profile = transformSource("src/app/(dashboard)/dashboard/profile/page.js", read("src/app/(dashboard)/dashboard/profile/page.js"));
  assert.ok(profile.includes("rouster9-backup-${stamp}.json"));
  assert.ok(profile.includes('download="rouster9-sp-metadata.xml"'));
  assert.ok(profile.includes('samlIssuer: "urn:9router:sp"'));

  const topology = transformSource(
    "src/app/(dashboard)/dashboard/usage/components/ProviderTopology.js",
    read("src/app/(dashboard)/dashboard/usage/components/ProviderTopology.js"),
  );
  assert.ok(topology.includes('alt="Rouster9"'));
  assert.ok(topology.includes("\n        Rouster9\n      </span>"));
});

test("inflected translated values are renamed too", () => {
  const fi = read("public/i18n/literals/fi.json");
  const next = renameI18nText(fi, "fi.json");
  // fi.json has 4 matches before: 2 kept sk_9router values, 2 inflected 9Router* forms renamed.
  assert.equal((next.match(/9router/gi) || []).length, 2);
  assert.ok(next.includes("Rouster9:n kautta"));
  assert.ok(next.includes("Rouster9:sta"));
  assert.equal(renameI18nText("nothing here", "x.json"), "nothing here");
  assert.throws(() => renameI18nText("9Routerin and 9Routerin", "x.json"), /x\.json/);
});

test("nothing of the original project is left to open in the header", () => {
  const header = transformSource("src/shared/components/Header.js", read("src/shared/components/Header.js"));
  assert.ok(!/<DonateModal|aria-label="Donate"/.test(header));
  const menu = transformSource("src/shared/components/HeaderMenu.js", read("src/shared/components/HeaderMenu.js"));
  assert.ok(!/<ChangelogModal|label="Change Log"/.test(menu));
  assert.ok(menu.includes('label="Shutdown"') && menu.includes('label="Logout"'));
});

test("i18n renamed keys still match the renamed page text", () => {
  // Every key with the name in public/i18n/literals/*.json whose original text occurs in a file
  // under src/ must, after both are renamed, still occur in the renamed source file.
  const literalsDir = path.join(root, "public/i18n/literals");
  const srcRoot = path.join(root, "src");
  const srcFiles = [];
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const p = path.join(dir, name);
      if (p.includes(`${path.sep}node_modules${path.sep}`)) continue;
      if (statSync(p).isDirectory()) { walk(p); continue; }
      if (/\.(js|jsx|mjs)$/.test(name)) srcFiles.push(p);
    }
  };
  walk(srcRoot);
  const sources = srcFiles.map((p) => [p, readFileSync(p, "utf8")]);
  let checked = 0;
  for (const name of readdirSync(literalsDir)) {
    if (!name.endsWith(".json")) continue;
    const data = JSON.parse(readFileSync(path.join(literalsDir, name), "utf8"));
    for (const key of Object.keys(data)) {
      if (!/9router/i.test(key)) continue;
      const owner = sources.find(([, text]) => text.includes(key));
      if (!owner) continue;
      const [file, text] = owner;
      checked++;
      const renamedFile = transformSource(path.relative(root, file), text);
      assert.ok(renamedFile.includes(renames(key)), `${name}: ${JSON.stringify(key)} in ${file}`);
    }
  }
  assert.ok(checked > 10, `expected to check real keys, checked ${checked}`);
});
