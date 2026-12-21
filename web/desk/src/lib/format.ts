/** Formatting, once: German money and dates as the bill prints them. */

const money = new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" });

const signedMoney = new Intl.NumberFormat("de-DE", {
  style: "currency",
  currency: "EUR",
  signDisplay: "exceptZero",
});

/** „96,10 €" from "96.10". */
export function eur(amount: string | number | null | undefined, signed = false): string {
  if (amount === null || amount === undefined || amount === "") return "—";
  const format = signed ? signedMoney : money;
  if (typeof amount === "string" && /^[+-]?\d+(?:\.\d+)?$/.test(amount)) {
    return format.format(amount as Intl.StringNumericLiteral);
  }
  const n = typeof amount === "number" ? amount : Number(amount);
  return Number.isFinite(n) ? format.format(n) : String(amount);
}

/** „05.10.2026" from "2026-10-05". */
export function date(iso: string | null | undefined): string {
  if (!iso) return "—";
  const [y, m, d] = iso.slice(0, 10).split("-");
  return d && m && y ? `${d}.${m}.${y}` : iso;
}

const MONTHS = [
  "Januar",
  "Februar",
  "März",
  "April",
  "Mai",
  "Juni",
  "Juli",
  "August",
  "September",
  "Oktober",
  "November",
  "Dezember",
];

/** „Oktober 2026" from "2026-10" or "2026-10-01". */
export function month(iso: string | null | undefined): string {
  if (!iso) return "—";
  const [y, m] = iso.split("-");
  const name = MONTHS[Number(m) - 1];
  return name && y ? `${name} ${y}` : iso;
}

/** The day after `iso`, and the first of the next month. */
export function plusDay(iso: string): string {
  const d = new Date(`${iso}T12:00:00Z`);
  d.setUTCDate(d.getUTCDate() + 1);
  return d.toISOString().slice(0, 10);
}

export function nextMonth(iso: string): string {
  const d = new Date(`${iso.slice(0, 7)}-01T12:00:00Z`);
  d.setUTCMonth(d.getUTCMonth() + 1);
  return d.toISOString().slice(0, 10);
}

/** Event type → a short German label for the timeline. */
export const EVENTS: Record<string, string> = {
  "de.telco.customer.created": "Kunde angelegt",
  "de.telco.customer.moved": "Umgezogen",
  "de.telco.customer.erased": "Kunde gelöscht",
  "de.telco.erasure.confirmed": "Löschanfrage beantwortet",
  "de.telco.order.changed": "Auftragsstand gemeldet",
  "de.telco.product.changed": "Vertragsstand gemeldet",
  "de.telco.billing-account.created": "Kundenkonto angelegt",
  "de.telco.billing-account.changed": "Kundenkonto geändert",
  "de.telco.contract.created": "Vertrag angelegt",
  "de.telco.contract.approved": "Zusammenfassung bestätigt",
  "de.telco.contract.voided": "Vertrag hinfällig",
  "de.telco.contract.termination-received": "Kündigung eingegangen",
  "de.telco.contract.renewal-notice-due": "Verlängerungshinweis fällig",
  "de.telco.contract.renewed": "Verlängert",
  "de.telco.contract.term-extended": "Laufzeit verlängert",
  "de.telco.contract.ended": "Vertrag beendet",
  "de.telco.subscription.created": "Anschluss bestellt",
  "de.telco.subscription.outage-credit-approved": "Ausfallentschädigung freigegeben",
  "de.telco.subscription.appointment-credit-approved": "Terminentschädigung freigegeben",
  "de.telco.subscription.activated": "Anschluss aktiv",
  "de.telco.subscription.restricted": "Gesperrt",
  "de.telco.subscription.restriction-lifted": "Entsperrt",
  "de.telco.subscription.plan-changed": "Tarif gewechselt",
  "de.telco.subscription.identifier-assigned": "Rufnummer/Kennung zugeordnet",
  "de.telco.subscription.termination-scheduled": "Ende geplant",
  "de.telco.subscription.ended": "Anschluss beendet",
  "de.telco.subscription.voided": "Anschluss hinfällig",
  "de.telco.bill.sealed": "Monat abgerechnet",
  "de.telco.bill.held": "Monat wartet",
  "de.telco.usage.batch-reconciled": "Nutzungsdatei abgeglichen",
};

/** A word for every event of the catalogue; a test compares the two. */
export function eventLabel(type: string): string {
  return EVENTS[type] ?? type;
}
