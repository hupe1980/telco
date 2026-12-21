import { createRootRoute, createRoute, createRouter } from "@tanstack/react-router";
import { Shell } from "./ui/Shell";
import { Abrechnung } from "./views/Abrechnung";
import { Anschlussnutzung } from "./views/Anschlussnutzung";
import { Eingang } from "./views/Eingang";
import { Gallery } from "./views/Gallery";
import { Konten } from "./views/Konten";
import { Konto } from "./views/Konto";
import { Mobilfunk } from "./views/Mobilfunk";
import { Netz } from "./views/Netz";
import { Neukunde } from "./views/Neukunde";
import { Nutzung } from "./views/Nutzung";
import { OnlineAbrechnung } from "./views/OnlineAbrechnung";
import { Preisbuch, Preisbuecher } from "./views/Preisbuch";
import { Stoerungen, Stoerungsfall } from "./views/Stoerungen";
import { Terminfaelle, Terminfall } from "./views/Terminfaelle";
import { NeuerTerminfall } from "./views/terminfaelle/forms";
import { Umstieg } from "./views/Umstieg";
import { Vorschlaege, Vorschlag } from "./views/Vorschlaege";
import { Webhooks } from "./views/Webhooks";
import { Zeitreise } from "./views/Zeitreise";

const root = createRootRoute({ component: Shell });

const text = (v: unknown) => (typeof v === "string" ? v : undefined);

const proposalView = (s: Record<string, unknown>): { ansicht?: "alle" } => ({
  ansicht: s.ansicht === "alle" ? "alle" : undefined,
});

export const routes = root.addChildren([
  createRoute({ getParentRoute: () => root, path: "/online-abrechnung", component: OnlineAbrechnung }),
  createRoute({
    getParentRoute: () => root,
    path: "/vorschlaege",
    component: Vorschlaege,
    validateSearch: proposalView,
  }),
  createRoute({
    getParentRoute: () => root,
    path: "/vorschlaege/$id",
    component: Vorschlag,
    validateSearch: proposalView,
  }),
  createRoute({ getParentRoute: () => root, path: "/", component: Eingang }),
  createRoute({ getParentRoute: () => root, path: "/dev/gallery", component: Gallery }),
  createRoute({
    getParentRoute: () => root,
    path: "/konten",
    component: Konten,
    validateSearch: (s: Record<string, unknown>): { q?: string } => ({ q: text(s.q) }),
  }),
  createRoute({ getParentRoute: () => root, path: "/konten/$account", component: Konto }),
  createRoute({
    getParentRoute: () => root,
    path: "/anschluesse/$subscription/nutzung",
    component: Anschlussnutzung,
    validateSearch: (s: Record<string, unknown>): { monat?: string } => ({ monat: text(s.monat) }),
  }),
  createRoute({ getParentRoute: () => root, path: "/mobilfunk", component: Mobilfunk }),
  createRoute({ getParentRoute: () => root, path: "/nutzung", component: Nutzung }),
  createRoute({ getParentRoute: () => root, path: "/stoerungen", component: Stoerungen }),
  createRoute({ getParentRoute: () => root, path: "/stoerungen/$id", component: Stoerungsfall }),
  createRoute({ getParentRoute: () => root, path: "/terminfaelle", component: Terminfaelle }),
  createRoute({
    getParentRoute: () => root,
    path: "/terminfaelle/neu",
    component: NeuerTerminfall,
    validateSearch: (s: Record<string, unknown>): { anschluss?: string } => ({
      anschluss: text(s.anschluss),
    }),
  }),
  createRoute({ getParentRoute: () => root, path: "/terminfaelle/$id", component: Terminfall }),
  createRoute({ getParentRoute: () => root, path: "/umstieg", component: Umstieg }),
  createRoute({ getParentRoute: () => root, path: "/netz", component: Netz }),
  createRoute({ getParentRoute: () => root, path: "/neukunde", component: Neukunde }),
  createRoute({
    getParentRoute: () => root,
    path: "/abrechnungen/$bill",
    component: Abrechnung,
    validateSearch: (s: Record<string, unknown>): { warum?: number } => ({
      warum: Number.isSafeInteger(Number(s.warum)) && Number(s.warum) > 0 ? Number(s.warum) : undefined,
    }),
  }),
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
