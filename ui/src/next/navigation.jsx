// `next/navigation` for the browser: the part of it the dashboard uses.
import { createContext, startTransition, useContext, useEffect, useMemo, useState } from "react";
import { matchRoute } from "../routes.js";

const Location = createContext(null);
const here = () => ({ pathname: window.location.pathname, search: window.location.search });
let show = () => {};

/** The server sends a page to the login when the session ended; without a page load, ask it. */
async function checkSession(pathname) {
  try {
    const answer = await fetch(pathname, { method: "HEAD", redirect: "manual", cache: "no-store" });
    if (answer.type === "opaqueredirect") window.location.assign(pathname);
  } catch {
    // Offline: the page reports its own failed requests.
  }
}

function toTop() {
  window.scrollTo(0, 0);
  for (const region of document.querySelectorAll(".lg-scroll-region")) region.scrollTop = 0;
}

function navigate(href, { replace = false, scroll = true } = {}) {
  const url = new URL(href, window.location.href);
  if (url.origin !== window.location.origin || !matchRoute(url.pathname)) {
    window.location[replace ? "replace" : "assign"](url.href);
    return;
  }
  const newPage = url.pathname !== window.location.pathname;
  window.history[replace ? "replaceState" : "pushState"](null, "", url.href);
  if (newPage) checkSession(url.pathname);
  show(here(), scroll);
}

// One object for good: pages name it in the dependencies of their effects.
const ROUTER = {
  push: (href, options) => navigate(href, options),
  replace: (href, options) => navigate(href, { ...options, replace: true }),
  back: () => window.history.back(),
  forward: () => window.history.forward(),
  refresh: () => window.location.reload(),
  prefetch: () => {},
};

export function LocationProvider({ children }) {
  const [location, setLocation] = useState(() => ({ ...here(), top: 0 }));

  useEffect(() => {
    // In a transition the current page stays until the code of the next one is loaded.
    show = (next, scroll) => startTransition(() => {
      setLocation((last) => ({ ...next, top: scroll ? last.top + 1 : last.top }));
    });
    const moved = () => {
      checkSession(window.location.pathname);
      show(here(), false);
    };
    window.addEventListener("popstate", moved);
    return () => window.removeEventListener("popstate", moved);
  }, []);

  useEffect(() => {
    if (location.top) toTop();
  }, [location.top]);

  return <Location.Provider value={location}>{children}</Location.Provider>;
}

export const useRouter = () => ROUTER;
export const usePathname = () => useContext(Location).pathname;

export function useSearchParams() {
  const { search } = useContext(Location);
  return useMemo(() => new URLSearchParams(search), [search]);
}

export function useParams() {
  const { pathname } = useContext(Location);
  return useMemo(() => matchRoute(pathname)?.params ?? {}, [pathname]);
}

export class NotFoundError extends Error {}

export function notFound() {
  throw new NotFoundError("Not found");
}
