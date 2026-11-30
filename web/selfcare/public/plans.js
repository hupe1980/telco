import { api, overview } from "./session.js";
import {
  card,
  date,
  details,
  el,
  errorText,
  feedback,
  field,
  grid,
  heading,
  KitElement,
  live,
  money,
  muted,
  stack,
} from "./ui.js";

function charges(title, lines) {
  if (!Array.isArray(lines)) return null;
  return details(
    title,
    lines.length
      ? el(
          "ul",
          {},
          lines.map((l) =>
            el(
              "li",
              {},
              el("div", { class: "sc-line" }, el("strong", {}, l.label), el("span", {}, money(l.amount))),
              muted(
                [
                  { "one-off": "Einmalig", recurring: "Grundpreis", discount: "Rabatt", usage: "Nutzung" }[
                    l.kind
                  ],
                  `${date(l.from)} – ${date(l.to)}`,
                ]
                  .filter(Boolean)
                  .join(" · "),
              ),
            ),
          ),
        )
      : muted("Keine Positionen."),
  );
}
function quoteCard(name, q) {
  return card(
    heading(name),
    muted(q.reference),
    el(
      "dl",
      {},
      el("dt", {}, "Im ersten Monat"),
      el("dd", {}, money(q.first)),
      el("dt", {}, "Folgemonat"),
      el("dd", {}, money(q.regular)),
    ),
    q.prices === "net"
      ? muted("Die einzelnen Positionen sind Nettobeträge. Die Monatssummen enthalten die Umsatzsteuer.")
      : null,
    charges("Positionen im Wechselmonat", q.first_lines),
    charges("Positionen im Folgemonat", q.following_lines),
  );
}
export class Plans extends KitElement {
  async view() {
    const data = await overview("billing");
    if (!data.subscriptions?.length || !data.plans?.length)
      return card(muted("Zurzeit steht kein Tarifvergleich zur Verfügung."));
    const sub = el(
      "select",
      {},
      data.subscriptions.map((s) => el("option", { value: s.id }, s.product || s.plan || s.id)),
    );
    const plan = el(
      "select",
      {},
      data.plans.map((p) => el("option", { value: p.reference }, p.name || p.reference)),
    );
    const from = el("input", { type: "date", required: true, min: data.as_of, value: data.as_of });
    const submit = el("button", { type: "submit" }, "Kosten vergleichen"),
      result = live();
    const form = el(
      "form",
      { class: "sc-stack" },
      grid(field("Anschluss", sub), field("Vergleichstarif", plan), field("Wechsel zum", from)),
      el("div", {}, submit),
      result,
    );
    const listPlans = () => {
      const selected = data.subscriptions.find((s) => s.id === sub.value);
      const plans = data.plans.filter((p) => !selected?.book || p.reference.startsWith(`${selected.book}/`));
      plan.replaceChildren(...plans.map((p) => el("option", { value: p.reference }, p.name || p.reference)));
      const other = plans.find((p) => p.reference !== `${selected?.book}/${selected?.plan}`);
      if (other) plan.value = other.reference;
      submit.disabled = !plans.length;
    };
    listPlans();
    sub.addEventListener("change", listPlans);
    let turn = 0;
    form.addEventListener("input", () => {
      ++turn;
      result.replaceChildren();
      submit.disabled = false;
    });
    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const id = ++turn;
      submit.disabled = true;
      result.replaceChildren(muted("Vorschau wird berechnet …"));
      try {
        const q = await api(
          `preview?${new URLSearchParams({ subscription: sub.value, plan: plan.value, from: from.value })}`,
        );
        if (id !== turn) return;
        result.replaceChildren(
          stack(
            heading(`Vergleich ab ${date(q.from)}`),
            grid(quoteCard("Aktueller Tarif", q.current), quoteCard("Vergleichstarif", q.proposed)),
            q.assumption ? muted(q.assumption) : null,
          ),
        );
      } catch (error) {
        if (id === turn) feedback(result, errorText(error), true);
      } finally {
        if (id === turn) submit.disabled = false;
      }
    });
    return card(
      muted("Vergleichen Sie die Kosten zum gewünschten Termin. Ihr Vertrag bleibt dabei bestehen."),
      form,
    );
  }
}
