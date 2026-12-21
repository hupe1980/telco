import { checkedReceipt, outageReceipts } from "./outage-receipts.js";
import { api } from "./session.js";
import { button, date, details, el, endpoint, errorText, euroCents, feedback, muted, stack } from "./ui.js";

const labels = {
  reported: "Störung gemeldet",
  received: "Antrag eingegangen",
  review: "In Prüfung",
  proposed: "Gutschrift vorgeschlagen",
  external: "Einzelfallprüfung beim Anbieter",
  zero: "Keine Gutschrift",
  pending: "Gutschrift freigegeben – noch nicht auf Ihrem Kundenkonto",
  posted: "An Ihr Kundenkonto übergeben",
};

export function outageCase(subscription, incident) {
  const path = `subscriptions/${endpoint(subscription)}/outages/${endpoint(incident.id)}`;
  const request = crypto.randomUUID();
  const status = el("div", { role: "status", "aria-atomic": "true" });
  const facts = stack();
  const claim = button("Entschädigung beantragen", () => run(true));
  const refresh = button("Stand abrufen", () => run(false));
  const receipts = outageReceipts(incident.id, path);
  claim.hidden = true;
  const pane = details(
    `Störung vom ${date(incident.reported_on)}`,
    facts,
    el("div", { class: "sc-row" }, refresh, claim),
    status,
    receipts.node,
  );
  let loaded = false;
  let busy = false;
  let awaitingClaim = false;
  pane.addEventListener("toggle", () => {
    if (pane.open && !loaded) void run(false);
  });
  async function run(submit) {
    if (busy || !pane.isConnected) return;
    busy = true;
    for (const control of [refresh, claim]) control.setAttribute("aria-disabled", "true");
    status.textContent = submit ? "Antrag wird übermittelt …" : "Fall wird geladen …";
    if (submit) awaitingClaim = true;
    try {
      const item = submit
        ? await api(`${path}/claims/${request}`, { method: "PUT", body: {} })
        : await api(path);
      if (!pane.isConnected) return;
      if (item?.id !== incident.id || item.subscription !== subscription)
        throw new Error("Der Störungsfall konnte nicht bestätigt werden.");
      const primary = item.claim ? checkedReceipt(item.claim, submit ? request : undefined) : null;
      const history = (item.claims || []).map((receipt) => checkedReceipt(receipt));
      const acknowledged = submit
        ? primary
        : awaitingClaim && [primary, ...history].find((r) => r?.id === request);
      if ((submit || acknowledged) && acknowledged?.channel !== "portal")
        throw new Error("Der Eingangsbeleg konnte nicht bestätigt werden.");
      loaded = true;
      const stateLabel =
        item.booking_status === "unavailable"
          ? "Gutschrift freigegeben – Stand derzeit nicht abrufbar"
          : item.external_settled
            ? "Extern ausgeglichen"
            : labels[item.state];
      facts.replaceChildren(el("strong", {}, stateLabel ?? "Stand beim Anbieter erfragen"));
      const rows = el("dl");
      for (const [label, value] of [
        ["Störung gemeldet am", date(item.reported_on)],
        ["Behoben am", item.repaired_on && date(item.repaired_on)],
        ["Bewertung bis einschließlich", item.through && date(item.through)],
        ["Laufende Schätzung", item.estimate_cents != null && euroCents(item.estimate_cents)],
        ["Berechnete Entschädigung", item.assessment_cents != null && euroCents(item.assessment_cents)],
        ["Freigegeben", item.approved_cents != null && euroCents(item.approved_cents)],
        ["Gutgeschrieben", item.booked_cents != null && euroCents(item.booked_cents)],
        ["Beleg", item.reference],
        ["Regel", item.rule],
      ]) {
        if (value) rows.append(el("dt", {}, label), el("dd", {}, value));
      }
      facts.append(rows);
      if (
        item.estimate_cents == null &&
        item.assessment_cents == null &&
        item.approved_cents == null &&
        !item.external_settled
      )
        facts.append(muted("Eine Entschädigung ist noch nicht berechnet."));
      if (item.external_settled)
        facts.append(muted("Eine bereits geleistete Entschädigung wurde bestätigt."));
      if (item.decision_reason) facts.append(el("p", {}, item.decision_reason));
      if (item.contact) facts.append(muted(`Kontakt für Rückfragen: ${item.contact}`));
      const hadFocus = document.activeElement === claim;
      if (acknowledged) awaitingClaim = false;
      claim.hidden = Boolean(primary) && !awaitingClaim;
      receipts.update(history, awaitingClaim ? null : primary, acknowledged);
      if (item.next_step) facts.append(el("p", {}, item.next_step));
      if (hadFocus && claim.hidden) receipts.focus();
      status.textContent = acknowledged
        ? "Antrag eingegangen. Ihr Eingangsbeleg ist verfügbar."
        : "Fallstand aktualisiert.";
    } catch (error) {
      if (pane.isConnected) {
        if (awaitingClaim) claim.textContent = "Denselben Antrag erneut senden";
        feedback(status, errorText(error), true);
      }
    } finally {
      busy = false;
      for (const control of [refresh, claim]) control.removeAttribute("aria-disabled");
    }
  }
  return pane;
}
