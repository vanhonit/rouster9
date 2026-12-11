import http from "node:http";
import https from "node:https";

const registryPrefix = "https://registry.npmjs.org/";
const base = process.env.NPM_REGISTRY_URL;
const originalGet = https.get;

if (base) {
  https.get = function patchedGet(url, ...args) {
    const value = typeof url === "string" ? url : url instanceof URL ? url.href : null;
    if (!value || !value.startsWith(registryPrefix)) return originalGet.call(this, url, ...args);
    const replacement = new URL(
      value.slice(registryPrefix.length),
      base.endsWith("/") ? base : `${base}/`,
    );
    return http.get(replacement, ...args);
  };
}
