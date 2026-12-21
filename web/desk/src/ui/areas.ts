import type { IconName } from "../design/Icon";

/** The Desk's areas: the rail, the palette and the `g` shortcuts read this one list. */
export const groups = [
  {
    name: "Arbeitsplatz",
    areas: [
      { to: "/", label: "Eingang", key: "e", icon: "tray" },
      { to: "/konten", label: "Konten", key: "k", icon: "person" },
      { to: "/stoerungen", label: "Störungsfälle", key: "s", icon: "warn" },
      { to: "/terminfaelle", label: "Terminfälle", key: "t", icon: "clock" },
      { to: "/vorschlaege", label: "Vorschläge", key: "v", icon: "sparkle" },
    ],
  },
  {
    name: "Abrechnung",
    areas: [
      { to: "/preisbuch", label: "Preisbuch", key: "p", icon: "doc" },
      { to: "/nutzung", label: "Gesprächsimporte", key: "g", icon: "download" },
      { to: "/mobilfunk", label: "Mobilfunk", key: "m", icon: "bars" },
      { to: "/online-abrechnung", label: "Online-Abrechnung", key: "o", icon: "flow" },
    ],
  },
  {
    name: "Betrieb",
    areas: [
      { to: "/netz", label: "Netz", key: "n", icon: "grid" },
      { to: "/umstieg", label: "Umstieg", key: "u", icon: "tune" },
      { to: "/webhooks", label: "Webhooks", key: "w", icon: "external" },
      { to: "/zeitreise", label: "Zeitreise", key: "r", icon: "renew" },
    ],
  },
] as const satisfies readonly {
  name: string;
  areas: readonly { to: string; label: string; key: string; icon: IconName }[];
}[];

export const areas = groups.flatMap((group) => [...group.areas]);
