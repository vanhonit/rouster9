// `GoogleAnalytics` of `@next/third-parties/google`.
import { useEffect } from "react";

export function GoogleAnalytics({ gaId }) {
  useEffect(() => {
    if (window.dataLayer) return;
    window.dataLayer = [];
    // The library reads the `arguments` object itself, not a list.
    window.gtag = function gtag() {
      window.dataLayer.push(arguments);
    };
    window.gtag("js", new Date());
    window.gtag("config", gaId);
    const script = document.createElement("script");
    script.async = true;
    script.src = `https://www.googletagmanager.com/gtag/js?id=${encodeURIComponent(gaId)}`;
    document.head.append(script);
  }, [gaId]);
  return null;
}
