// Builds the dashboard for the Rust server (rust/app/src/dashboard.rs) from the React files in
// ../src, which stay unchanged: the few Next.js modules they import are replaced by src/next/*.
// The output folder has the layout the server reads: manifest.json, pages/ and assets/.
// Usage: UI_OUT=<new folder> npx vite build
import { mkdirSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build, defineConfig, transformWithOxc } from "vite";
import { brandPlugin, renameI18nFiles, writeBrandIcons } from "./brand.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..");
const output = path.resolve(process.env.UI_OUT || path.join(root, "rust/app/target/dashboard.new"));
const srcRoot = path.join(root, "src");
const next = (name) => path.join(here, "src/next", name);
const PAGE = "pages/index.html";

const alias = [
  { find: /^next\/image$/, replacement: next("image.jsx") },
  { find: /^next\/link$/, replacement: next("link.jsx") },
  { find: /^next\/navigation$/, replacement: next("navigation.jsx") },
  { find: /^next\/dynamic$/, replacement: next("dynamic.jsx") },
  // Next.js gives browser code this stand-in; provider headers read it while the module loads.
  { find: /^(node:)?os$/, replacement: next("os.js") },
  { find: /^@\//, replacement: `${srcRoot}/` },
  { find: /^open-sse\//, replacement: `${path.join(root, "open-sse")}/` },
];

/** The UI keeps JSX in .js files. */
const jsxInJs = {
  name: "jsx-in-js",
  enforce: "pre",
  transform(code, id) {
    const file = id.split("?")[0];
    if (!file.startsWith(srcRoot) || !file.endsWith(".js")) return null;
    return transformWithOxc(code, file, { lang: "jsx", jsx: { runtime: "automatic" } });
  },
};

/** The addresses that exist: the server answers 404 for any other, as before. */
async function addresses() {
  const { output: [bundle] } = await build({
    configFile: false,
    root: here,
    logLevel: "error",
    publicDir: false,
    plugins: [brandPlugin(srcRoot)],
    resolve: { alias },
    ssr: { noExternal: true },
    build: { ssr: "src/addresses.js", write: false, minify: false },
  });
  const code = Buffer.from(bundle.code).toString("base64");
  const { AI_PROVIDERS, MEDIA_PROVIDER_KINDS, CLI_TOOLS, PLAIN_ROUTES, webmanifest } =
    await import(`data:text/javascript;base64,${code}`);
  const kinds = MEDIA_PROVIDER_KINDS.map((kind) => kind.id);
  const media = Object.values(AI_PROVIDERS).flatMap((provider) =>
    (provider.serviceKinds ?? ["llm"])
      .filter((kind) => kinds.includes(kind))
      .map((kind) => `/dashboard/media-providers/${kind}/${provider.id}`));
  const pages = [
    ...PLAIN_ROUTES,
    ...Object.keys(CLI_TOOLS).map((id) => `/dashboard/cli-tools/${id}`),
    ...kinds.map((kind) => `/dashboard/media-providers/${kind}`),
    ...media,
  ];
  const prefixes = [
    "/dashboard/providers/",
    "/dashboard/media-providers/combo/",
    "/dashboard/media-providers/embedding/custom-embedding-",
  ];
  return { pages: [...new Set(pages)].sort(), prefixes, webmanifest: webmanifest() };
}

const forRustServer = {
  name: "for-rust-server",
  apply: "build",
  async closeBundle(error) {
    if (error) return;
    const { pages, prefixes, webmanifest } = await addresses();
    const page = { html: PAGE, rsc: PAGE, segments: {} };
    mkdirSync(path.join(output, "pages"), { recursive: true });
    renameSync(path.join(output, "assets/index.html"), path.join(output, PAGE));
    writeFileSync(path.join(output, "assets/manifest.webmanifest"), JSON.stringify(webmanifest));
    writeFileSync(path.join(output, "manifest.json"), JSON.stringify({
      param: "nrparamplaceholder",
      pages: Object.fromEntries(pages.map((route) => [route, page])),
      templates: prefixes.map((prefix) => ({ prefix, ...page })),
      notFound: PAGE,
    }));
    // The copies of public/ get the new name and logo; public/ itself stays as upstream has it.
    const renamedLiterals = renameI18nFiles(path.join(output, "assets"));
    writeBrandIcons(path.join(output, "assets"), path.join(here, "brand/favicon.svg"));
    console.log(`Dashboard saved in ${output}: ${pages.length} pages, ${prefixes.length} templates, ${renamedLiterals} i18n files renamed`);
  },
};

const text = (value) => (value === undefined ? "undefined" : JSON.stringify(value));

export default defineConfig({
  root: here,
  publicDir: path.join(root, "public"),
  plugins: [brandPlugin(srcRoot), jsxInJs, forRustServer],
  resolve: { alias },
  css: { postcss: root },
  define: {
    "process.env.NODE_ENV": '"production"',
    "process.env.NEXT_PUBLIC_CLOUD_URL": text(process.env.NEXT_PUBLIC_CLOUD_URL),
    "process.env": "({})",
  },
  build: {
    outDir: path.join(output, "assets"),
    // The login check of the server lets this address through: the login page needs its files.
    assetsDir: "_next/static",
    emptyOutDir: false,
    chunkSizeWarningLimit: 2000,
    reportCompressedSize: false,
    rolldownOptions: {
      onLog(level, log, handle) {
        // "use client" has no meaning here.
        if (log.code !== "MODULE_LEVEL_DIRECTIVE") handle(level, log);
      },
    },
  },
});
