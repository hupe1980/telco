import { caseState, invoiceViewer } from "./bills.js";
import { stateName } from "./service.js";
import { api, changes, clearOverview } from "./session.js";
import {
  button,
  card,
  date,
  el,
  endpoint,
  errorText,
  feedback,
  KitElement,
  live,
  muted,
  saveText,
  stack,
} from "./ui.js";

const formatReceipt = (r, type) => {
  if (type === "objection")
    return [
      caseState(r.status),
      `Beleg: ${r.id}`,
      `Rechnung: ${r.bill} · Position ${Number(r.line) + 1}`,
      r.reason,
      r.answer,
    ]
      .filter(Boolean)
      .join("\n");
  return [
    stateName(r.status),
    r.text,
    r.effective_on ? `Vertragsende: ${date(r.effective_on)}` : null,
    r.dispatch_reference ? `Versandnachweis: ${r.dispatch_reference}` : null,
    `Beleg: ${r.id}`,
  ]
    .filter(Boolean)
    .join("\n");
};
function entry(doc) {
  const { read_path, kind, data: d, issued, title, sender } = doc;
  const badge = el("span", { class: "sc-badge" }, d.read_on ? "Gelesen" : "Ungelesen");
  const opened = async () => {
    if (d.read_on || badge.textContent === "Gelesen") return;
    await api(read_path, { method: "PUT" });
    badge.textContent = "Gelesen";
    clearOverview();
  };
  const summary = el("summary", {}, title);
  const body = stack(
    muted(`${sender} · Ausgestellt am ${date(issued)}`),
    d.dispatched_on ? muted(`Versand dokumentiert: ${date(d.dispatched_on)}`) : null,
  );
  const item = el("details", {}, summary, body);
  let show;
  if (kind === "bill") {
    const v = invoiceViewer(d.id, opened);
    body.append(v.node);
    show = v.open;
  } else {
    const text = formatReceipt(d, kind);
    const warning = live();
    body.append(
      ...text.split("\n").map((s) => el("p", {}, s)),
      ...(kind === "objection" && d.remedy_bill
        ? [el("a", { href: `/?bill=${endpoint(d.remedy_bill)}` }, "Zugehörigen Korrekturbeleg öffnen")]
        : []),
      el(
        "div",
        {},
        button("Beleg speichern", () =>
          saveText(`beleg-${d.id}.txt`, [title, date(issued), text].join("\n")),
        ),
      ),
      warning,
    );
    show = async () => {
      try {
        await opened();
        warning.replaceChildren();
      } catch (error) {
        feedback(warning, errorText(error), true);
      }
    };
  }
  item.addEventListener("toggle", () => {
    if (item.open) void show();
  });
  return el("li", {}, el("div", { class: "sc-row" }, badge, muted(date(issued))), item);
}
export class Mailbox extends KitElement {
  connectedCallback() {
    super.connectedCallback();
    changes.addEventListener("documents", this.connect);
  }
  disconnectedCallback() {
    super.disconnectedCallback();
    changes.removeEventListener("documents", this.connect);
  }
  async view() {
    const { documents, unavailable } = await api("mailbox");
    const errors = [];
    if (unavailable.includes("billing"))
      errors.push("Die Belege der Abrechnung sind zurzeit nicht verfügbar.");
    if (unavailable.includes("service")) errors.push("Die Vertragsbelege sind zurzeit nicht verfügbar.");
    return card(
      errors.length
        ? stack(
            ...errors.map((e) => el("p", { class: "sc-alert" }, e)),
            el(
              "div",
              {},
              button("Postfach erneut laden", () => this.load()),
            ),
          )
        : null,
      documents.length
        ? el("ul", {}, documents.map(entry))
        : !errors.length
          ? muted("Ihr Postfach ist leer.")
          : null,
    );
  }
}
