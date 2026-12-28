// The dashboard without Next.js: the pages of src/app under the providers of src/app/layout.js.
import { Component, lazy, Suspense } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/inter";
import "@/app/globals.css";
import "./main.css";
import { RuntimeI18nProvider } from "@/i18n/RuntimeI18nProvider";
import DashboardLayout from "@/shared/components/layouts/DashboardLayout";
import { ThemeProvider } from "@/shared/components/ThemeProvider";
import { CLI_TOOLS } from "@/shared/constants/cliTools";
import { LocationProvider, notFound, NotFoundError, useParams, usePathname } from "./next/navigation.jsx";
import { matchRoute, ROUTES } from "./routes.js";

// These pages are server components. All they add is a machine id that no client component reads.
const endpoint = async () => {
  const { default: Client } = await import("@/app/(dashboard)/dashboard/endpoint/EndpointPageClient");
  return { default: () => <Client machineId="" /> };
};
const SERVER_PAGES = {
  "/dashboard": endpoint,
  "/dashboard/endpoint": endpoint,
  "/dashboard/cli-tools": async () => {
    const { default: Client } = await import("@/app/(dashboard)/dashboard/cli-tools/CLIToolsPageClient");
    return { default: () => <Client machineId="" /> };
  },
  "/dashboard/cli-tools/[toolId]": async () => {
    const { default: Client } = await import("@/app/(dashboard)/dashboard/cli-tools/[toolId]/ToolDetailClient");
    return {
      default: function ToolDetailPage() {
        const { toolId } = useParams();
        if (!Object.hasOwn(CLI_TOOLS, toolId)) notFound();
        return <Client toolId={toolId} machineId="" />;
      },
    };
  },
};

const files = import.meta.glob([
  "../../src/app/**/page.js",
  "!../../src/app/page.js",
  "!../../src/app/*/dashboard/page.js",
  "!../../src/app/*/dashboard/endpoint/page.js",
  "!../../src/app/*/dashboard/cli-tools/**/page.js",
]);
const loaders = { ...SERVER_PAGES };
for (const [file, load] of Object.entries(files)) {
  loaders[file.slice("../../src/app".length, -"/page.js".length).replace("/(dashboard)", "")] = load;
}
const wrong = [
  ...ROUTES.filter((route) => !loaders[route]),
  ...Object.keys(loaders).filter((route) => !ROUTES.includes(route)),
];
if (wrong.length) throw new Error(`ui/src/routes.js does not match src/app: ${wrong.join(", ")}`);
const PAGES = Object.fromEntries(Object.entries(loaders).map(([route, load]) => [route, lazy(load)]));

function NotFound() {
  return (
    <div className="flex h-dvh flex-col items-center justify-center gap-3 text-text-main">
      <h1 className="text-2xl font-semibold">404</h1>
      <p className="text-sm text-text-muted">This page could not be found.</p>
      <a className="text-sm text-primary hover:underline" href="/dashboard">Dashboard</a>
    </div>
  );
}

class PageErrors extends Component {
  state = { error: null };

  static getDerivedStateFromError(error) {
    return { error };
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    if (error instanceof NotFoundError) return <NotFound />;
    return (
      <div className="flex h-dvh flex-col items-center justify-center gap-3 text-text-main">
        <p className="text-sm">This page failed: {String(error.message ?? error)}</p>
        <button type="button" className="text-sm text-primary hover:underline" onClick={() => window.location.reload()}>
          Reload
        </button>
      </div>
    );
  }
}

function CurrentPage() {
  const pathname = usePathname();
  const found = matchRoute(pathname);
  if (!found) return <NotFound />;
  const Page = PAGES[found.route];
  // The key starts a page with another id afresh, as Next.js does.
  const page = <PageErrors key={pathname}><Page /></PageErrors>;
  if (!found.route.startsWith("/dashboard")) return <Suspense fallback={null}>{page}</Suspense>;
  return <DashboardLayout><Suspense fallback={null}>{page}</Suspense></DashboardLayout>;
}

// A page left open during an update asks for files the new build no longer has: load it again, once.
window.addEventListener("vite:preloadError", () => {
  const last = Number(sessionStorage.getItem("ui-reload"));
  if (Date.now() - last < 30_000) return;
  sessionStorage.setItem("ui-reload", String(Date.now()));
  window.location.reload();
});

// The root address and the advertising landing of the original project both open the dashboard;
// /landing stays in routes.js so the address check above still passes.
if (["/", "/landing"].includes(window.location.pathname)) window.history.replaceState(null, "", "/dashboard");
createRoot(document.getElementById("root")).render(
  <LocationProvider>
    <ThemeProvider>
      <RuntimeI18nProvider><CurrentPage /></RuntimeI18nProvider>
    </ThemeProvider>
  </LocationProvider>,
);
