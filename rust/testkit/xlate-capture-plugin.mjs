// A vitest plugin: wraps the exports of the translator files so the test suite's calls are
// reported (rust/testkit/xlate-capture.mjs). The sources on disk are never touched.
const TARGETS = /\/open-sse\/translator\/(request|response)\/[^/]+\.js$|\/open-sse\/translator\/index\.js$/;

export default function xlateCapture() {
  return {
    name: "xlate-capture",
    enforce: "post",
    transform(code, id) {
      const path = id.split("?")[0];
      if (!TARGETS.test(path)) return null;
      const names = [];
      const wrapped = code.replace(/^export function (\w+)\(/gm, (_match, name) => {
        names.push(name);
        return `function __xorig_${name}(`;
      });
      if (names.length === 0) return null;
      const wrappers = names
        .map(
          (name) =>
            `export function ${name}(...__a) {\n` +
            `  const __r = __xorig_${name}(...__a);\n` +
            `  globalThis.__xcap && globalThis.__xcap(${JSON.stringify(path)}, ${JSON.stringify(name)}, __a, __r);\n` +
            `  return __r;\n` +
            `}`,
        )
        .join("\n");
      return { code: `${wrapped}\n${wrappers}\n`, map: null };
    },
  };
}
