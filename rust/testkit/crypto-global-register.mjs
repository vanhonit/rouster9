// A Node preload for rust-anything (`--node-arg=--import=<this file>`), beside
// crypto-random-register.mjs: that one redirects MODULE imports of "crypto" / "node:crypto" to
// crypto-random-shim.mjs; this one does the same and also replaces `randomUUID` on the GLOBAL
// crypto object (Web Crypto), which `crypto.randomUUID()` without an import uses
// (open-sse/translator/request/openai-to-gemini.js). The bytes come from Math.random, which
// rust-anything pins while it records and diffs, so a recording that holds such ids is the same
// on every run and a port replays it from pinned::random().
import { register } from "node:module";
import { pathToFileURL } from "node:url";

register("./crypto-random-loader.mjs", import.meta.url);

const shim = pathToFileURL(new URL("./crypto-random-shim.mjs", import.meta.url).pathname).href;
const { randomUUID } = await import(shim);
Object.defineProperty(globalThis.crypto, "randomUUID", { value: randomUUID, configurable: true, writable: true });
