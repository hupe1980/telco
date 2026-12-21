/**
 * The accessible names a view does not show as text, in one place. A visible label comes
 * first; the design guard refuses an `aria-label` written in a component.
 */
export const names = {
  areas: "Bereiche",
  positions: "Abgerechnete Positionen",
  evidence: "Belege",
  reconciliation: "Abgleich mit Vermittlungsdaten",
  sessions: "Abrechnungssitzungen",
  proposalView: "Vorschlagsansicht",
  palette: "Befehle",
  commands: "Bereiche und Aktionen",
  account: (name: string, number: string) => `${name || "Gelöschter Kunde"}, Konto ${number}`,
};
