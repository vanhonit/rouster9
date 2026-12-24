// The pages of src/app by address. Next.js reads them from the folder names; the build and the
// router both read this list, and main.jsx fails loudly when a page file is not in it.
export const ROUTES = [
  "/login",
  "/callback",
  "/landing",
  "/dashboard",
  "/dashboard/basic-chat",
  "/dashboard/cli-tools",
  "/dashboard/cli-tools/[toolId]",
  "/dashboard/combos",
  "/dashboard/console-log",
  "/dashboard/endpoint",
  "/dashboard/media-providers/web",
  "/dashboard/media-providers/[kind]",
  "/dashboard/media-providers/combo/[id]",
  "/dashboard/media-providers/[kind]/[id]",
  "/dashboard/mitm",
  "/dashboard/profile",
  "/dashboard/providers",
  "/dashboard/providers/new",
  "/dashboard/providers/[id]",
  "/dashboard/proxy-pools",
  "/dashboard/pxpipe",
  "/dashboard/quota",
  "/dashboard/settings/pricing",
  "/dashboard/skills",
  "/dashboard/token-saver",
  "/dashboard/translator",
  "/dashboard/usage",
];

export const PLAIN_ROUTES = ROUTES.filter((route) => !route.includes("["));

const MATCHERS = ROUTES.map((route) => ({ route, parts: route.split("/") }));

/** The first route that fits: a fixed name stands before a changing one in the list. */
export function matchRoute(pathname) {
  const given = pathname.replace(/\/+$/, "").split("/");
  for (const { route, parts } of MATCHERS) {
    if (parts.length !== given.length) continue;
    const params = {};
    const fits = parts.every((part, at) => {
      if (!part.startsWith("[")) return part === given[at];
      params[part.slice(1, -1)] = given[at];
      return given[at] !== "";
    });
    if (fits) return { route, params };
  }
  return null;
}
