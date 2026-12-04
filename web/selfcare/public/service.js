import { outageCase } from "./outages.js";
import { api, invalidate, overview } from "./session.js";
import {
  button,
  card,
  date,
  details,
  el,
  endpoint,
  errorText,
  euroCents,
  feedback,
  field,
  grid,
  heading,
  KitElement,
  live,
  muted,
  saveText,
  stack,
} from "./ui.js";

const states = {
  ordered: "Bestellt",
  active: "Aktiv",
  restricted: "Gesperrt",
  terminating: "Kündigung vorgemerkt",
  ended: "Beendet",
  voided: "Aufgehoben",
  issued: "Ausgestellt",
  dispatched: "Versandt",
  agreed: "Vereinbart",
  failed: "Termin fehlgeschlagen",
  "called-off": "Termin abgesagt",
  done: "Durchgeführt",
  review: "In Prüfung",
  approved: "Genehmigt",
  registered: "Erfasst",
  reported: "Gemeldet",
  fixed: "Behoben",
  requested: "Beantragt",
  scheduled: "Termin bestätigt",
  delayed: "Verzögert",
  completed: "Abgeschlossen",
  cancelled: "Abgesagt",
  warned: "Sperre angekündigt",
  lifted: "Aufgehoben",
  confirmed: "Vom Netz bestätigt",
  accepted: "Eingegangen",
  declined: "Abgelehnt",
};
export const stateName = (s) => states[s] ?? "Status beim Anbieter erfragen";
const categoryName = (c) =>
  ({ premium: "Premium-Dienste", international: "Auslandsverbindungen" })[c] ?? "Kostenpflichtiger Dienst";
function attribution(f) {
  return [
    f.source ? muted(`Gemeldet durch: ${f.source}`) : null,
    f.next_step ? el("p", {}, `Nächster Schritt: ${f.next_step}`) : null,
    f.expected_on ? muted(`Voraussichtlich am ${date(f.expected_on)}`) : null,
  ];
}
function timeline(facts) {
  if (!Array.isArray(facts) || !facts.length) return null;
  return details(
    "Verlauf anzeigen",
    el(
      "ol",
      {},
      facts.map((f) =>
        el("li", {}, stack(el("span", {}, `${date(f.date)} · ${stateName(f.status)}`), ...attribution(f))),
      ),
    ),
  );
}
function amountRow(label, value) {
  return value == null ? null : [el("dt", {}, label), el("dd", {}, euroCents(value))];
}
function outage(fact, history) {
  if (!fact) return muted("Es liegt keine Störungsmeldung vor.");
  return stack(
    el("strong", {}, stateName(fact.status)),
    muted(`Gemeldet am ${date(fact.reported_on || fact.date)}`),
    fact.updated_on ? muted(`Letzte Meldung: ${date(fact.updated_on)}`) : null,
    ...attribution(fact),
    fact.estimate_cents == null ? muted("Eine Entschädigung ist noch nicht berechnet.") : null,
    el(
      "dl",
      {},
      amountRow("Laufende Schätzung", fact.estimate_cents),
      amountRow("Beantragt", fact.claimed_cents),
      amountRow("Genehmigt", fact.approved_cents),
      amountRow("Gutgeschrieben", fact.booked_cents),
    ),
    fact.through ? muted(`Bewertung bis einschließlich ${date(fact.through)}`) : null,
    fact.eligible === false ? muted("Für diesen Zeitraum wurde kein Anspruch festgestellt.") : null,
    el(
      "dl",
      {},
      amountRow("Monatliches Entgelt", fact.monthly_fee_cents),
      amountRow("Berücksichtigte Minderung", fact.reduction_cents),
    ),
    fact.journal ? muted(`Buchungsbeleg: ${fact.journal}`) : null,
    fact.rule ? muted(`Berechnungsregel: ${fact.rule}`) : null,
    timeline(history.filter((f) => !fact.incident || f.incident === fact.incident)),
  );
}
function progress(label, fact, history) {
  return stack(
    el("h4", {}, label),
    fact
      ? stack(
          el("p", {}, stateName(fact.status)),
          muted(`Stand: ${date(fact.date)}`),
          ...attribution(fact),
          timeline(history),
        )
      : muted("Es liegt keine Meldung vor."),
  );
}
function blockLine(row) {
  const action = row.blocked ? "Sperren" : "Freigeben";
  return el(
    "li",
    {},
    el("strong", {}, categoryName(row.category)),
    el("p", {}, `${action} · ${stateName(row.status)}`),
    muted(date(row.date)),
  );
}
function blocks(sub) {
  const category = el(
    "select",
    {},
    el("option", { value: "premium" }, "Premium-Dienste"),
    el("option", { value: "international" }, "Auslandsverbindungen"),
  );
  const action = el(
    "select",
    {},
    el("option", { value: "block" }, "Sperren"),
    el("option", { value: "unblock" }, "Freigeben"),
  );
  const send = el("button", { type: "submit" }, "Änderung beantragen");
  const result = live();
  let id = crypto.randomUUID();
  const renew = () => {
    id = crypto.randomUUID();
    result.replaceChildren();
  };
  const form = el(
    "form",
    { class: "sc-stack" },
    field("Dienst", category),
    field("Gewünschte Änderung", action),
    el("div", {}, send),
    result,
  );
  form.addEventListener("change", renew);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    send.disabled = true;
    category.disabled = true;
    action.disabled = true;
    try {
      const response = await api(`subscriptions/${endpoint(sub.id)}/blocks/${id}`, {
        method: "PUT",
        body: { category: category.value, blocked: action.value === "block" },
      });
      if (!form.isConnected) return;
      const text = `${categoryName(category.value)} · ${action.selectedOptions[0].textContent} · ${stateName(response.status)} · ${response.id || id}`;
      feedback(result, text);
      result.append(button("Beleg speichern", () => saveText(`sperrauftrag-${id}.txt`, text)));
      invalidate();
    } catch (error) {
      feedback(result, errorText(error), true);
    } finally {
      send.disabled = false;
      category.disabled = false;
      action.disabled = false;
    }
  });
  return details(
    "Kostenpflichtige Dienste verwalten",
    sub.selective_blocks?.length
      ? el("ul", {}, sub.selective_blocks.map(blockLine))
      : muted("Keine Sperraufträge erfasst."),
    el("div", { class: "sc-panel" }, form),
  );
}
function serviceCard(sub) {
  const arrears = sub.arrears;
  const history = (kind) => (sub.timeline || []).filter((f) => f.kind === kind);
  return card(
    heading(sub.product),
    el("div", {}, el("span", { class: "sc-badge" }, stateName(sub.state))),
    details(
      "Störung und Entschädigung",
      sub.outage?.managed ? null : outage(sub.outage, history("outage")),
      (sub.outages ?? []).map((incident) => outageCase(sub.id, incident)),
    ),
    details(
      "Termine",
      sub.appointments?.length
        ? el(
            "ul",
            {},
            sub.appointments.map((a) =>
              el(
                "li",
                {},
                stack(
                  el("strong", {}, date(a.appointment_on)),
                  el("p", {}, stateName(a.status)),
                  ...attribution(a),
                  el(
                    "dl",
                    {},
                    amountRow("Genehmigt", a.approved_cents),
                    amountRow("Gutgeschrieben", a.booked_cents),
                  ),
                ),
              ),
            ),
          )
        : muted("Kein Termin gemeldet."),
    ),
    details(
      "Anbieterwechsel und Rufnummer",
      stack(
        progress("Anbieterwechsel", sub.switch, history("switch")),
        progress("Rufnummernmitnahme", sub.porting, history("porting")),
      ),
    ),
    blocks(sub),
    arrears
      ? details(
          "Sperre wegen Zahlungsverzugs",
          stack(
            el("strong", {}, stateName(arrears.status)),
            muted(date(arrears.date)),
            ...attribution(arrears),
            el(
              "dl",
              {},
              amountRow("Überfälliger Betrag", arrears.amount_cents),
              amountRow("Davon strittig", arrears.disputed_cents),
            ),
            arrears.reference ? muted(`Nachweis: ${arrears.reference}`) : null,
            el("a", { href: "#rechnung" }, "Rechnungsposition beanstanden"),
          ),
        )
      : null,
  );
}
function supportLinks(path, contact) {
  const links = [];
  if (path?.startsWith("/") && new URL(path, location.origin).origin === location.origin) {
    links.push(el("a", { href: path }, "Anbieter kontaktieren"));
  }
  if (/^[^\s@?#]+@[^\s@?#]+$/.test(contact?.email || "")) {
    links.push(
      el("a", { href: `mailto:${encodeURIComponent(contact.email).replace("%40", "@")}` }, contact.email),
    );
  }
  if (/^\+?[0-9 ()/-]{3,40}$/.test(contact?.phone || "")) {
    links.push(el("a", { href: `tel:${contact.phone.replace(/[^0-9+]/g, "")}` }, contact.phone));
  }
  return links.length
    ? stack(el("h4", {}, "Kundenservice"), el("div", { class: "sc-row" }, ...links))
    : muted("Den Kontakt Ihres Anbieters finden Sie in Ihren Vertragsunterlagen.");
}
export class Service extends KitElement {
  async view() {
    const data = await overview("service");
    const support = supportLinks(this.getAttribute("support-url"), data.support);
    if (!data.subscriptions?.length)
      return card(muted("Diesem Konto ist aktuell kein Anschluss zugeordnet."), support);
    return stack(
      muted(`Stand: ${date(data.as_of)}`),
      grid(...data.subscriptions.map((sub) => serviceCard(sub))),
      support,
    );
  }
}
