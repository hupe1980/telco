import { api, invalidate, overview, portalUrl } from "./session.js";
import {
  button,
  card,
  date,
  details,
  el,
  endpoint,
  errorText,
  feedback,
  field,
  grid,
  heading,
  KitElement,
  live,
  money,
  muted,
  paragraph,
  saveText,
  stack,
  status,
} from "./ui.js";

const words = {
  de: {
    lines: "Positionen",
    net: "Netto",
    lineGross: "Positionsbeträge einschließlich Umsatzsteuer",
    lineNet: "Positionsbeträge zuzüglich Umsatzsteuer",
    tax: "Umsatzsteuer",
    sum: "Summe",
    elsewhere:
      "Die Rechnung für diesen Monat erhalten Sie getrennt. Zu zahlen ist der Betrag auf dieser Rechnung. Hier sehen Sie, wie er entsteht.",
    itemisation: "Einzelverbindungsnachweis anzeigen",
    noCalls: "Für diesen Monat ist kein Einzelverbindungsnachweis verfügbar.",
    callPdf: "Einzelverbindungsnachweis als PDF",
    objection: "Position beanstanden",
    reason: "Was stimmt an dieser Position nicht?",
    send: "Einwand einreichen",
    proof: "Abrechnung nachrechnen",
    link: "Prüfung öffnen",
    expires: "Gültig bis",
    revoke: "Prüflinks widerrufen",
    revoked: "Die Prüflinks wurden widerrufen.",
    receipt: "Einwand eingegangen",
    save: "Beleg speichern",
    item: "Position",
    noLines: "Keine Positionen vorhanden.",
  },
  "de-easy": {
    lines: "Das bezahlen Sie",
    net: "Preis ohne Steuer",
    lineGross: "Die Preise enthalten die Steuer.",
    lineNet: "Die Steuer kommt zu den Preisen dazu.",
    tax: "Steuer",
    sum: "Preis mit Steuer",
    elsewhere:
      "Das ist nicht Ihre Rechnung. Sie bekommen noch eine Rechnung. Bitte bezahlen Sie nur diese Rechnung.",
    itemisation: "Liste der Anrufe zeigen",
    noCalls: "Für diesen Monat gibt es keine Liste der Anrufe.",
    callPdf: "Liste der Anrufe als PDF",
    objection: "Hier stimmt etwas nicht",
    reason: "Was ist falsch?",
    send: "Einwand senden",
    proof: "Preise prüfen",
    link: "Prüfung öffnen",
    expires: "Der Link gilt bis",
    revoke: "Prüf-Links sperren",
    revoked: "Die Links sind gesperrt.",
    receipt: "Ihr Einwand ist angekommen",
    save: "Beleg speichern",
    item: "Teil",
    noLines: "Hier stehen keine Kosten.",
  },
  en: {
    lines: "Lines",
    net: "Net",
    lineGross: "Line amounts include VAT",
    lineNet: "Line amounts exclude VAT",
    tax: "VAT",
    sum: "Total",
    elsewhere:
      "You receive the invoice for this month separately. Pay the amount on that invoice. Here you see how it is made up.",
    itemisation: "Show itemised calls",
    noCalls: "No itemised calls are available for this month.",
    callPdf: "Save itemised calls as PDF",
    objection: "Dispute this line",
    reason: "What is wrong with this line?",
    send: "Submit objection",
    proof: "Verify invoice",
    link: "Open verification",
    expires: "Valid until",
    revoke: "Revoke verification links",
    revoked: "The verification links have been revoked.",
    receipt: "Objection received",
    save: "Save receipt",
    item: "Line",
    noLines: "No lines.",
  },
};
export const caseState = (value) =>
  ({
    received: "Eingegangen",
    open: "Offen",
    pending: "In Prüfung",
    answered: "Beantwortet",
    resolved: "Abgeschlossen",
    accepted: "Anerkannt",
    declined: "Abgelehnt",
    rejected: "Abgelehnt",
    upheld: "Anerkannt",
    review: "In Prüfung",
  })[value] ?? "In Bearbeitung";
export const billPath = (id) => `bills/${endpoint(id)}`;
const langKey = (lang) => (Object.hasOwn(words, lang) ? lang : "de");
const billApi = (id, lang) => api(`${billPath(id)}?lang=${langKey(lang)}`);
function receiptText(r, line, reason, w) {
  return [w.receipt, r.id, date(r.received_on), `${w.item} ${Number(line) + 1}`, reason].join("\n");
}
function dispute(id, line, lang) {
  const w = words[lang],
    notice = live();
  const reason = el("textarea", { required: true, maxlength: 1000 });
  const submit = el("button", { type: "submit" }, w.send);
  let request = crypto.randomUUID();
  reason.addEventListener("input", () => {
    request = crypto.randomUUID();
    reason.setCustomValidity("");
  });
  const form = el("form", { class: "sc-stack" }, field(w.reason, reason), el("div", {}, submit), notice);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const value = reason.value.trim();
    if (!value) {
      reason.setCustomValidity(w.reason);
      reason.reportValidity();
      return;
    }
    submit.disabled = true;
    reason.readOnly = true;
    try {
      const r = await api(`${billPath(id)}/objections/${request}`, {
        method: "PUT",
        body: { line, reason: value },
      });
      if (!form.isConnected) return;
      const text = receiptText(r, line, value, w);
      feedback(notice, `${w.receipt} · ${r.id}`);
      notice.append(button(w.save, () => saveText(`einwand-${r.id}.txt`, text)));
      invalidate();
    } catch (error) {
      feedback(notice, errorText(error), true);
      submit.disabled = false;
      reason.readOnly = false;
    }
  });
  return details(w.objection, form);
}
function lineList(lines, lang, id) {
  const w = words[lang];
  if (!lines?.length) return paragraph(w.noLines);
  return el(
    "ol",
    {},
    lines.map((l) => {
      const range = [l.from, l.to]
        .filter(Boolean)
        .map((x) => date(x, lang))
        .join(" – ");
      return el(
        "li",
        {},
        stack(
          el(
            "div",
            { class: "sc-line" },
            el("strong", {}, l.label || l.item),
            el("strong", {}, money(l.amount, lang)),
          ),
          range ? muted(range) : null,
          l.why ? paragraph(l.why) : null,
          id ? dispute(id, l.line, lang) : null,
        ),
      );
    }),
  );
}
function copyLink(href, lang) {
  const status = live(),
    en = lang === "en";
  const copy = button(
    en ? "Copy link" : "Link kopieren",
    async () => {
      try {
        await navigator.clipboard.writeText(href);
        status.replaceChildren(muted(en ? "Copied." : "Link kopiert."));
      } catch {
        const input = el("input", { type: "text", readonly: true, value: href });
        status.replaceChildren(
          field(en ? "Select and copy this link" : "Link zum Kopieren markieren", input),
        );
        input.focus();
        input.select();
      }
    },
    "sc-link",
  );
  return el("div", {}, copy, status);
}
function verify(id, lang) {
  const w = words[lang],
    notice = live();
  const create = button(w.proof, async () => {
    create.disabled = true;
    try {
      const data = await api(`${billPath(id)}/verification`, { method: "POST" });
      const url = new URL(data.path, location.origin);
      if (url.origin !== location.origin || !url.pathname.startsWith("/nachrechnen/"))
        throw new Error("Prüflink nicht verfügbar.");
      const qr = data.qr_path ? new URL(data.qr_path, location.origin) : null;
      notice.replaceChildren(
        stack(
          el("div", { class: "sc-row" }, el("a", { href: url.href }, w.link), copyLink(url.href, lang)),
          muted(`${w.expires}: ${date(data.expires_on, lang)}`),
          qr?.origin === url.origin && qr.pathname.startsWith("/nachrechnen/")
            ? el("img", {
                src: qr.href,
                alt: lang === "en" ? "QR code for this verification link" : "QR-Code für diesen Prüflink",
                width: "144",
                height: "144",
              })
            : null,
        ),
      );
    } catch (error) {
      feedback(notice, errorText(error), true);
    } finally {
      create.disabled = false;
    }
  });
  const revoke = button(
    w.revoke,
    async () => {
      revoke.disabled = true;
      try {
        await api(`${billPath(id)}/verification`, { method: "DELETE" });
        feedback(notice, w.revoked);
      } catch (error) {
        feedback(notice, errorText(error), true);
      } finally {
        revoke.disabled = false;
      }
    },
    "sc-link",
  );
  return stack(
    muted(
      lang === "en"
        ? "Anyone with this link can see service periods, quantities and amounts. Creating a new link replaces earlier links."
        : "Wer den Prüflink erhält, sieht Zeiträume, Mengen und Beträge. Ein neuer Link ersetzt frühere Links.",
    ),
    el("div", { class: "sc-row" }, create, revoke),
    notice,
  );
}
function itemisation(id, lang) {
  const w = words[lang];
  const panel = live();
  const path = `${billPath(id)}/itemisation`;
  const show = button(w.itemisation, async () => {
    show.disabled = true;
    panel.setAttribute("aria-busy", "true");
    try {
      const statement = await api(path);
      panel.replaceChildren(
        muted(statement.prices === "gross" ? w.lineGross : w.lineNet),
        el(
          "ul",
          {},
          statement.calls.map((call) =>
            el(
              "li",
              {},
              el("time", { datetime: call.answered_at }, call.answered_at),
              " · ",
              call.destination,
              ` · ${call.seconds} s · ${lang === "en" ? "Billed" : "Berechnet"}: ${call.billed_units} s · ${money(call.amount, lang)}`,
              call.lines.length ? ` · ${w.item} ${call.lines.map((line) => line + 1).join(", ")}` : null,
            ),
          ),
        ),
        el("a", { href: portalUrl(`${path}?format=pdf`), download: "" }, w.callPdf),
      );
    } catch (error) {
      if (error.status === 404) panel.replaceChildren(muted(w.noCalls));
      else {
        feedback(panel, errorText(error), true);
        show.disabled = false;
      }
    } finally {
      panel.removeAttribute("aria-busy");
    }
  });
  return stack(show, panel);
}

function invoiceBody(data, lang) {
  const w = words[lang];
  return el(
    "div",
    { class: "sc-stack", lang: lang === "de-easy" ? "de" : lang },
    status("info", w.elsewhere),
    el(
      "dl",
      {},
      el("dt", {}, w.net),
      el("dd", {}, money(data.net, lang)),
      el("dt", {}, w.tax),
      el("dd", {}, money(data.vat, lang)),
      el("dt", {}, w.sum),
      el("dd", {}, money(data.gross, lang)),
    ),
    el("h4", {}, w.lines),
    data.prices === "gross" ? muted(w.lineGross) : data.prices === "net" ? muted(w.lineNet) : null,
    lineList(data.lines, lang, data.id),
    itemisation(data.id, lang),
    verify(data.id, lang),
  );
}
// Both the invoice list and mailbox use the same viewer. Record reading only after content arrives.
export function invoiceViewer(id, onRead) {
  const select = el(
    "select",
    {},
    el("option", { value: "de" }, "Deutsch"),
    el("option", { value: "de-easy" }, "Leichte Sprache"),
    el("option", { value: "en", lang: "en" }, "English"),
  );
  const content = live(),
    status = live();
  let attempt = 0,
    unread = Boolean(onRead);
  const render = async () => {
    const version = ++attempt;
    const lang = select.value;
    content.replaceChildren(muted("Abrechnung wird geladen …"));
    try {
      const data = await billApi(id, lang);
      if (version !== attempt || !content.isConnected) return;
      content.replaceChildren(invoiceBody(data, lang));
      if (unread) {
        try {
          await onRead();
          unread = false;
          status.replaceChildren();
        } catch (error) {
          feedback(status, errorText(error), true);
        }
      }
    } catch (error) {
      if (version === attempt) {
        feedback(content, errorText(error), true);
        content.append(button("Erneut laden", render));
      }
    }
  };
  select.addEventListener("change", render);
  const node = stack(field("Lesefassung", select), content, status);
  return { node, open: render };
}
export function sealedEntry(b, onRead) {
  const viewer = invoiceViewer(b.id, onRead);
  // The month names it: its number stands on no invoice the customer gets.
  const month = date(b.period.slice(0, 7));
  const entry = details(
    `${b.kind === "final" ? `Schlussabrechnung ${month}` : month} · ${money(b.gross)}`,
    muted(`Nummer ${b.number}, abgerechnet am ${date(b.sealed_on)}`),
    viewer.node,
  );
  if (new URLSearchParams(location.search).get("bill") === b.id) entry.open = true;
  let loaded = false;
  entry.addEventListener("toggle", () => {
    if (entry.open && !loaded) {
      loaded = true;
      void viewer.open();
    }
  });
  return entry;
}
export class Bills extends KitElement {
  async view() {
    const { as_of, open, bills } = await overview("billing");
    const estimate = el(
      "div",
      { class: "sc-hero sc-stack" },
      heading("Nächste Abrechnung"),
      open ? el("strong", { class: "sc-amount" }, money(open.gross)) : null,
      open
        ? paragraph(`Vorschau ${date((open.period || "").slice(0, 7))} · Stand ${date(as_of)}`)
        : paragraph("Die laufende Abrechnung ist nicht verfügbar."),
      open
        ? details(
            "So setzt sich der Betrag zusammen",
            stack(
              open.prices === "net"
                ? muted(words.de.lineNet)
                : open.prices === "gross"
                  ? muted(words.de.lineGross)
                  : null,
              lineList(open.lines, "de"),
              open.usage_state
                ? muted(
                    {
                      "no-records": "Für diesen Zeitraum ist noch keine Nutzung eingegangen.",
                      included: "Die gemeldete Nutzung ist im Tarif enthalten.",
                      charged: "Ein Teil der gemeldeten Nutzung wird gesondert berechnet.",
                    }[open.usage_state] || "Zum Verbrauch liegt keine Auskunft vor.",
                  )
                : null,
            ),
          )
        : null,
    );
    return grid(
      estimate,
      card(
        heading("Abgerechnete Monate"),
        bills.length
          ? bills.map((b) =>
              sealedEntry(b, async () => {
                if (b.read_on) return;
                await api(`mailbox/bill:${endpoint(b.id)}/read?version=issued`, { method: "PUT" });
                invalidate();
              }),
            )
          : muted("Es ist noch kein Monat abgerechnet."),
      ),
    );
  }
}
