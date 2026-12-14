// A Node preload for rust-anything (`--node-arg=--import=<this file>`): the environment pin of
// ADR-034 (option 2: the environment is an input given to both sides).
//
// When `NROUTER_PIN_CWD`, `NROUTER_PIN_TMPDIR` and `NROUTER_PIN_PLATFORM` are set, the original
// sees exactly those values wherever it reads the process environment: `process.cwd()`,
// `os.tmpdir()` and `process.platform` (a module-level `const X = process.cwd()` reads the
// pinned value too: a preload runs before any module of the original loads). The port reads the
// same three variables through `nr_jsw::env` (cwd(), tmpdir(), platform()); without them both
// sides read the real environment, which is what production does.
//
// Without the variables this file changes nothing.
import { syncBuiltinESMExports } from "node:module";
import os from "node:os";

const cwd = process.env.NROUTER_PIN_CWD;
const tmpdir = process.env.NROUTER_PIN_TMPDIR;
const platform = process.env.NROUTER_PIN_PLATFORM;

if (cwd) {
  process.cwd = () => cwd;
}
if (tmpdir) {
  os.tmpdir = () => tmpdir;
  // A named import (`import { tmpdir } from "node:os"`) is a live binding of the built-in
  // module's namespace: this syncs it to the replaced property; a default import sees it at once.
  syncBuiltinESMExports();
}
if (platform) {
  Object.defineProperty(process, "platform", { value: platform, configurable: true, writable: true });
}
