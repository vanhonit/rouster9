import { register } from "node:module";
// The F4 oracle is the F3 oracle plus the app-side swaps: the F3 loader supplies the scripted
// executor, the fake-runtime recorders and the streamHandler stubs. Hooks run last-registered-
// first, so f4-loader is registered AFTER f3-loader: on a file both define (tokenRefresh.js,
// bypassHandler.js) the F4 swap wins and the F4 swap re-exports the real module's other names.
register("./f3-loader.mjs", import.meta.url);
register("./f4-loader.mjs", import.meta.url);
register("./alias-loader.mjs", import.meta.url);
// `@/models` is a directory import (src/models/index.js): the directory-index resolver maps
// `@/x` to src/x.js or src/x/index.js; registered last so it runs before alias-loader.
register("./d1-dir-index.mjs", import.meta.url);
register("./env-pin-register.mjs", import.meta.url);
