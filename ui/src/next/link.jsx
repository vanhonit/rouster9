// `next/link`: a link that opens a dashboard page without loading the document again.
import { matchRoute } from "../routes.js";
import { useRouter } from "./navigation.jsx";

export default function Link({ href, replace, scroll, prefetch: _prefetch, onClick, ...rest }) {
  const router = useRouter();
  const open = (event) => {
    onClick?.(event);
    const elsewhere = event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
    const target = event.currentTarget.target;
    if (event.defaultPrevented || elsewhere || (target && target !== "_self") || rest.download !== undefined) return;
    const url = new URL(event.currentTarget.href);
    // Everything that is no page (a file, another site, a place in this page) is the browser's.
    if (url.origin !== window.location.origin || url.hash || !matchRoute(url.pathname)) return;
    event.preventDefault();
    router[replace ? "replace" : "push"](url.href, { scroll });
  };
  return <a {...rest} href={href} onClick={open} />;
}
