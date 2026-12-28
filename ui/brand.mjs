// The build-time rename to Rouster9 (ADR-064): this fork of 9router cannot carry its name, but
// src/ must stay byte-identical to upstream. So the rename happens while building: text a person
// reads gets "Rouster9", every identifier and functional value keeps the old name.
//
// Used by ui/vite.config.mjs (the plugin, the copied i18n files, the favicon) and checked by
// ui/brand.test.mjs. Plain functions, no dependencies beyond node built-ins.
import { copyFileSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

export const NEW_NAME = "Rouster9";
const OLD_NAME = /9router/gi;

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

// Values that keep the old name: saved keys, headers, ids, storage keys, paths, commands and the
// generated config snippets of the CLI tool cards. Found first; nothing inside them is renamed.
const KEEP = [
  // Keys, headers and settings of the server that other programs read.
  "sk_9router", "x-9router-", "_9router", "urn:9router", "custom:9Router",
  "9router.locale", "9router.cliToolEndpointPresets", "9router.cliToolApiKeyPresets",
  "9router:endpoint-presets-changed", "9router:api-key-presets-changed",
  // Provider and model ids inside the config files of CLI tools.
  "9router/", "providers.9router", "model_providers.9router", "provider-9router.env",
  "model.9router", "  9router:", "9router-prev",
  // Commands a user runs.
  "--provider-profile 9router", "/model 9router", "npx 9router",
  "npm i -g 9router@latest", "npm i -g 9router",
  // The value "9router"/"9Router" on its own: config keys, and CopilotToolCard compares the name.
  '"9router"', '"9Router"', "'9router'", "'9Router'", "`9router`", "`9Router`",
  '"9router-', '"9Router-',
  // Name and comment lines of the generated config snippets.
  "9Router Configuration for Codex CLI", 'name = "9Router', "managed by 9Router",
  // The third-party VS Code extension 9Router for Github Copilot.
  "9Router for Github Copilot", "9router-for-github-copilot", "9Router: Configure Server",
  "9Router extension", "9Router models",
  // Addresses and paths.
  "9router.com", "decolua/9router", ".9router", "9router.new", "9router.bak",
  "9router-root-ca", "9router-mitm-pwd", "9router-pxpipe-host", "9router-xmd-", "9router-relay",
  // Example placeholders of the OIDC setup (an example of another server, not our name).
  "application/o/9router/", '"9router-dashboard"',
  // The CLI command shown in a <code> element of the update panel.
  ">9router</code>", ">9Router</code>",
];

const keepPattern = new RegExp(KEEP.map(escapeRegExp).join("|"), "gi");

const isWord = (ch) => /[A-Za-z0-9_]/.test(ch);

// Renames every standalone 9router/9Router that is not inside a kept value. Identifiers such as
// has9Router are skipped because a letter, digit or underscore sits right next to the name.
export function renames(text) {
  const spans = [...text.matchAll(keepPattern)].map((m) => [m.index, m.index + m[0].length]);
  let out = "";
  let last = 0;
  for (const match of text.matchAll(OLD_NAME)) {
    const at = match.index;
    const before = at > 0 ? text[at - 1] : "";
    const end = at + match[0].length;
    const after = end < text.length ? text[end] : "";
    const kept = spans.some(([start, stop]) => at >= start && at < stop);
    if (kept || isWord(before) || isWord(after)) continue;
    out += text.slice(last, at) + NEW_NAME;
    last = end;
  }
  return out + text.slice(last);
}

// Exact texts with an expected count, relative to the repository root: the few renames the general
// rule cannot decide (and two texts that must change, not just rename). If upstream edits one, the
// build fails here with the file named, instead of silently showing the old name.
export const SPECIALS = [
  { file: "src/app/(dashboard)/dashboard/usage/components/ProviderTopology.js",
    from: 'alt="9Router"', to: 'alt="Rouster9"', count: 1 },
  { file: "src/app/(dashboard)/dashboard/usage/components/ProviderTopology.js",
    from: "\n        9Router\n      </span>", to: "\n        Rouster9\n      </span>", count: 1 },
  { file: "src/shared/constants/config.js",
    from: 'name: "9Router Proxy"', to: 'name: "Rouster9"', count: 1 },
  { file: "src/app/manifest.js",
    from: "short_name: '9Router'", to: "short_name: 'Rouster9'", count: 1 },
  // The donate button and the Change Log entry belong to the original project: both go, with the
  // addresses they fetched. Nothing may call 9router.com.
  { file: "src/shared/components/Header.js",
    from: `        <button
          type="button"
          onClick={() => setDonateOpen(true)}
          className="hidden sm:flex h-9 items-center gap-1.5 px-3.5 rounded-full lg-inset text-sm font-medium text-text-muted transition-colors hover:text-text-main"
          aria-label="Donate"
        >
          <span aria-hidden="true" className="material-symbols-outlined text-brand-500" style={{ fontSize: "18px" }}>volunteer_activism</span>
          <span className="hidden sm:inline">Donate</span>
        </button>
`, to: "", count: 1 },
  { file: "src/shared/components/Header.js",
    from: "      <DonateModal isOpen={donateOpen} onClose={() => setDonateOpen(false)} />\n", to: "", count: 1 },
  { file: "src/shared/components/HeaderMenu.js",
    from: `            <MenuItem
              icon="history"
              label="Change Log"
              onClick={() => { close(); setChangelogOpen(true); }}
            />
            <div role="separator" className="my-1 h-px bg-border-subtle" />
`, to: "", count: 1 },
  { file: "src/shared/components/HeaderMenu.js",
    from: "      <ChangelogModal isOpen={changelogOpen} onClose={() => setChangelogOpen(false)} />\n", to: "", count: 1 },
  { file: "src/shared/constants/config.js",
    from: 'donateUrl: "https://9router.com/api/donate"', to: 'donateUrl: ""', count: 1 },
  { file: "src/shared/constants/config.js",
    from: 'changelogUrl: "https://raw.githubusercontent.com/decolua/9router/refs/heads/master/CHANGELOG.md"',
    to: 'changelogUrl: ""', count: 1 },
  { file: "src/app/(dashboard)/dashboard/profile/page.js",
    from: "9router-backup-", to: "rouster9-backup-", count: 1 },
  { file: "src/app/(dashboard)/dashboard/profile/page.js",
    from: "9router-sp-metadata.xml", to: "rouster9-sp-metadata.xml", count: 1 },
  { file: "src/app/login/page.js",
    from: 'Forgot password? Open <code className="bg-sidebar px-1 rounded">9router</code> CLI on the host → <b>Settings</b> → <b>Reset Password to Default</b>.',
    to: "Forgot password? The README explains how to reset it.", count: 1 },
];

const sameFile = (id, entry) => id.replace(/\\/g, "/").endsWith(entry.file);

// Applies the special texts of one file. Throws naming the file when a text is not there as often
// as expected, so an upstream change is noticed.
export function applySpecials(file, code, entries = SPECIALS) {
  let out = code;
  for (const entry of entries) {
    if (!sameFile(file, entry)) continue;
    const found = out.split(entry.from).length - 1;
    if (found !== entry.count) {
      throw new Error(
        `brand: expected ${entry.count} occurrence(s) of ${JSON.stringify(entry.from)} in ${entry.file}, found ${found}`);
    }
    out = out.split(entry.from).join(entry.to);
  }
  return out;
}

// What the plugin does to one module: the special texts first, then the prose renames.
export function transformSource(file, code) {
  return renames(applySpecials(file, code));
}

// Translated values that attach a suffix to the name (Finnish cases such as "9Routerin kautta"):
// the standalone rule cannot catch inflected forms, so they are listed here with an expected count.
const I18N_TEXTS = [
  { from: "9Routerin", to: "Rouster9:n", count: 1 },
  { from: "9Routerista", to: "Rouster9:sta", count: 1 },
];

// Renames the raw text of one copied i18n file: keys and values get the same rule as the page
// text, plus the exact inflected forms above. Files without a form skip it; a file that has it
// a different number of times than expected fails the build with the file named.
export function renameI18nText(text, file) {
  let out = text;
  for (const entry of I18N_TEXTS) {
    const found = out.split(entry.from).length - 1;
    if (found === 0) continue;
    if (found !== entry.count) {
      throw new Error(
        `brand: expected ${entry.count} occurrence(s) of ${JSON.stringify(entry.from)} in ${file || "i18n file"}, found ${found}`);
    }
    out = out.split(entry.from).join(entry.to);
  }
  return renames(out);
}

/** Renames .js/.jsx/.mjs files under src/ before anything else reads them: the JSX transform
 * turns JSX text into structure the rules cannot match, so this must run first (enforce "pre"). */
export function brandPlugin(srcRoot) {
  return {
    name: "brand-renames",
    enforce: "pre",
    transform(code, id) {
      const file = id.split("?")[0];
      if (!file.startsWith(srcRoot) || !/\.(js|jsx|mjs)$/.test(file)) return null;
      return { code: transformSource(file, code), map: null };
    },
  };
}

// The i18n literals of public/ are copied into the output, never edited there. Rename their keys
// and values with the same rule: a key is the English text of the page, so a renamed key must
// equal the renamed text or the translation silently stops working.
export function renameI18nFiles(assetsDir) {
  const dir = path.join(assetsDir, "i18n", "literals");
  let renamed = 0;
  for (const name of readdirSync(dir)) {
    if (!name.endsWith(".json")) continue;
    const file = path.join(dir, name);
    const next = renameI18nText(readFileSync(file, "utf8"), name);
    if (next.includes(NEW_NAME)) {
      writeFileSync(file, next);
      renamed++;
    }
  }
  return renamed;
}

// Puts the placeholder logo over the copied icons of upstream. It is a vector image, so one file
// serves every size.
export function writeBrandIcons(assetsDir, iconPath) {
  for (const name of ["favicon.svg", "icons/icon-192.svg", "icons/icon-512.svg"]) {
    copyFileSync(iconPath, path.join(assetsDir, name));
  }
}
