// The answers of `os-browserify`, which Next.js puts in the place of `os` in browser code.
export const platform = () => "browser";
export const arch = () => "javascript";
export const type = () => "Browser";
export const release = () => (typeof navigator === "undefined" ? "" : navigator.appVersion);
export const hostname = () => (typeof location === "undefined" ? "" : location.hostname);
export const homedir = () => "/";
export const tmpdir = () => "/tmp";
export const EOL = "\n";
export default { platform, arch, type, release, hostname, homedir, tmpdir, EOL };
