import { api } from "./session.js";
import { button, details, el, errorText, feedback, field, saveText, stack } from "./ui.js";

const uuid = /^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i;
const channels = { portal: "Kundenportal", phone: "Telefon", mail: "Schriftlich", desk: "Persönlich" };
const berlin = new Intl.DateTimeFormat("de-DE", {
  timeZone: "Europe/Berlin",
  dateStyle: "medium",
  timeStyle: "long",
});

export function checkedReceipt(receipt, expected) {
  if (
    !receipt ||
    !uuid.test(receipt.id) ||
    (expected && receipt.id !== expected) ||
    !Object.hasOwn(channels, receipt.channel) ||
    !/^\d{4}-\d{2}-\d{2}$/.test(receipt.received_on) ||
    typeof receipt.received_at !== "string" ||
    !/(?:Z|[+-]\d\d:\d\d)$/i.test(receipt.received_at) ||
    !Number.isFinite(Date.parse(receipt.received_at))
  )
    throw new Error("Der Eingangsbeleg konnte nicht bestätigt werden.");
  return receipt;
}

export function outageReceipts(caseId, path) {
  let selected;
  let listed = [];
  let recovered;
  let options;
  let searchVersion = 0;
  const info = el("dl", { class: "sc-intake-facts" });
  const save = button("Eingangsbeleg speichern", () => {
    if (!selected) return;
    const rows = [
      `Eingangsbeleg: ${selected.id}`,
      `Störungsfall: ${caseId}`,
      `Eingangsweg: ${channels[selected.channel]}`,
      `Eingang (Berliner Zeit): ${berlin.format(new Date(selected.received_at))}`,
      `Zeitstempel: ${selected.received_at}`,
    ];
    saveText(`eingangsbeleg-${selected.id}.txt`, `${rows.join("\n")}\n`);
  });
  const card = stack(
    el("h4", {}, "Ausgewählter Eingangsbeleg"),
    info,
    el("p", { class: "sc-muted" }, `Störungsfall: ${caseId}`),
    el("div", {}, save),
  );
  const choices = el("select");
  const chooser = field("Eingangsbeleg auswählen", choices);
  const number = el("input", {
    type: "text",
    required: true,
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "none",
  });
  const status = el("div", { role: "status", "aria-atomic": "true" });
  const lookup = el(
    "form",
    { class: "sc-stack" },
    field("Belegnummer suchen", number),
    el("div", {}, el("button", { type: "submit" }, "Beleg öffnen")),
  );
  const node = stack(details("Gespeicherten Beleg finden", lookup, status), chooser, card);
  chooser.hidden = card.hidden = true;

  function show(receipt) {
    selected = receipt;
    card.hidden = !receipt;
    info.replaceChildren();
    options = new Map(listed.map((item) => [item.id, item]));
    if (recovered) options.set(recovered.id, recovered);
    if (receipt) {
      options.set(receipt.id, receipt);
      const stamp = el(
        "time",
        { datetime: receipt.received_at },
        berlin.format(new Date(receipt.received_at)),
      );
      info.append(
        el("dt", {}, "Belegnummer"),
        el("dd", {}, receipt.id),
        el("dt", {}, "Eingang (Berliner Zeit)"),
        el("dd", {}, stamp),
        el("dt", {}, "Eingangsweg"),
        el("dd", {}, channels[receipt.channel]),
      );
    }
    choices.replaceChildren();
    if (!receipt) choices.append(el("option", { value: "" }, "Bitte auswählen"));
    for (const item of options.values()) {
      choices.append(
        el(
          "option",
          { value: item.id },
          `${berlin.format(new Date(item.received_at))} · ${channels[item.channel]} · ${item.id}`,
        ),
      );
    }
    choices.value = receipt?.id ?? "";
    chooser.hidden = options.size <= (receipt ? 1 : 0);
  }

  function cancelLookup() {
    ++searchVersion;
    number.removeAttribute("aria-invalid");
    status.replaceChildren();
  }
  choices.addEventListener("change", () => {
    cancelLookup();
    show(options.get(choices.value));
  });
  number.addEventListener("input", cancelLookup);
  lookup.addEventListener("submit", async (event) => {
    event.preventDefault();
    cancelLookup();
    const version = searchVersion;
    const id = number.value.trim().toLowerCase();
    show(undefined);
    if (!uuid.test(id)) {
      number.setAttribute("aria-invalid", "true");
      feedback(status, "Geben Sie die vollständige Belegnummer mit Bindestrichen ein.", true);
      number.focus();
      return;
    }
    status.textContent = "Eingangsbeleg wird gesucht …";
    try {
      const found = await api(`${path}/claims/${id}`);
      if (!node.isConnected || version !== searchVersion) return;
      recovered = checkedReceipt(found, id);
      show(recovered);
      status.textContent = "Eingangsbeleg gefunden.";
    } catch (error) {
      if (node.isConnected && version === searchVersion)
        feedback(
          status,
          error.status === 404
            ? "Für diese Störung wurde kein Beleg mit dieser Nummer gefunden."
            : errorText(error),
          true,
        );
    }
  });

  return {
    node,
    focus: () => save.focus(),
    update(history, primary, acknowledged) {
      listed = history;
      if (acknowledged) {
        cancelLookup();
        recovered = acknowledged;
      }
      // A case refresh can bring different receipts into the bounded history.
      show(acknowledged || selected || (searchVersion === 0 ? primary : undefined));
    },
  };
}
