import { createRootRoute, createRoute, createRouter } from "@tanstack/react-router";
import { Shell } from "./ui/Shell";
import { Eingang } from "./views/Eingang";
import { Konten } from "./views/Konten";
import { Konto } from "./views/Konto";
import { Neukunde } from "./views/Neukunde";
import { Preisbuch, Preisbuecher } from "./views/Preisbuch";
import { Rechnung } from "./views/Rechnung";
import { Webhooks } from "./views/Webhooks";
import { Zeitreise } from "./views/Zeitreise";

const root = createRootRoute({ component: Shell });

const text = (v: unknown) => (typeof v === "string" ? v : undefined);

export const routes = root.addChildren([
  createRoute({ getParentRoute: () => root, path: "/", component: Eingang }),
  createRoute({
    getParentRoute: () => root,
    path: "/konten",
    component: Konten,
    validateSearch: (s: Record<string, unknown>): { q?: string } => ({ q: text(s.q) }),
  }),
  createRoute({ getParentRoute: () => root, path: "/konten/$account", component: Konto }),
  createRoute({ getParentRoute: () => root, path: "/neukunde", component: Neukunde }),
  createRoute({ getParentRoute: () => root, path: "/rechnungen/$bill", component: Rechnung }),
  createRoute({ getParentRoute: () => root, path: "/zeitreise", component: Zeitreise }),
  createRoute({ getParentRoute: () => root, path: "/webhooks", component: Webhooks }),
  createRoute({ getParentRoute: () => root, path: "/preisbuch", component: Preisbuecher }),
  createRoute({
    getParentRoute: () => root,
    path: "/preisbuch/$ref",
    component: Preisbuch,
    validateSearch: (s: Record<string, unknown>): { gegen?: string } => ({ gegen: text(s.gegen) }),
  }),
]);

export const router = createRouter({ routeTree: routes, defaultPreload: "intent" });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
