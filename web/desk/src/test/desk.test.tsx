import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { Problem } from "../ui/bits";
import { BillFrame } from "../views/Rechnung";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());

describe("a service's problem", () => {
  it("is shown verbatim, with its code, service and fix", () => {
    render(
      <Problem
        error={
          new ApiError(
            "billd",
            422,
            "bill.held",
            "invoice email missing for a business account",
            "invoice_email",
          )
        }
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("invoice email missing for a business account");
    expect(screen.getByRole("alert")).toHaveTextContent("bill.held");
    expect(screen.getByRole("alert")).toHaveTextContent("billd");
    expect(screen.getByRole("alert")).toHaveTextContent("invoice_email");
  });

  it("names the service that cannot be reached", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Promise.reject(new TypeError("network"))),
    );
    open("/");
    expect(await screen.findAllByText(/antwortet nicht/)).not.toHaveLength(0);
  });
});

describe("the bill frame", () => {
  it("runs nothing: an empty sandbox and the page as srcdoc", () => {
    render(<BillFrame html="<h1>Rechnung</h1><script>parent.x=1</script>" title="Rechnung R-1" />);
    const frame = screen.getByTitle("Rechnung R-1");
    expect(frame).toHaveAttribute("sandbox", "");
    expect(frame.getAttribute("sandbox")).not.toMatch(/allow-scripts|allow-same-origin/);
    expect(frame.getAttribute("srcdoc")).toContain("<h1>Rechnung</h1>");
  });
});

describe("the Desk navigation", () => {
  it("supports modified search shortcuts and leaves single-character input alone", async () => {
    serve({
      "/api/billd/holds": { items: [], next: null },
      "/api/contractd/status": { status: "ok", subscribers: [] },
    });
    open("/");
    const main = await screen.findByRole("main");
    main.focus();
    fireEvent.keyDown(main, { key: "/" });
    expect(main).toHaveFocus();
    fireEvent.keyDown(main, { key: "k", ctrlKey: true });
    expect(screen.getByRole("textbox", { name: "Kunden suchen" })).toHaveFocus();
  });
});

describe("Konten", () => {
  it("asks nothing until two characters", async () => {
    const seen = serve({ "/api/billd/clock": { today: "2026-10-05", kind: "test" } });
    open("/konten?q=M");
    expect(await screen.findByText("Ab zwei Zeichen wird gesucht.")).toBeInTheDocument();
    expect(seen.filter((p) => p.startsWith("/api/contractd/customers"))).toEqual([]);
  });

  it("opens customer results with the search button", async () => {
    serve({
      "/api/billd/holds": { items: [], next: null },
      "/api/contractd/status": { status: "ok" },
      "/api/contractd/customers": { items: [], next: null },
    });
    open("/");
    await userEvent.type(await screen.findByRole("textbox", { name: "Kunden suchen" }), " Anna ");
    await userEvent.click(screen.getByRole("button", { name: "Suchen" }));
    expect(await screen.findByText("Niemand passt zu „Anna“.")).toBeVisible();
    expect(screen.getByRole("textbox", { name: "Kunden suchen" })).toHaveFocus();
  });

  it("uses the same field for a bookmarked search and live edits", async () => {
    const seen = serve({ "/api/contractd/customers": { items: [], next: null } });
    open("/konten?q=Anna");
    const input = await screen.findByRole("textbox", { name: "Kunden suchen" });
    expect(input).toHaveValue("Anna");
    expect(screen.getAllByRole("textbox")).toHaveLength(1);
    await userEvent.type(input, "b");
    expect(await screen.findByText("Niemand passt zu „Annab“.")).toBeVisible();
    expect(seen).toContain("/api/contractd/customers?q=Annab");
  });

  it("keeps the earlier matches when loading the last page and starts a new search at the beginning", async () => {
    const person = (id: string) => ({ id, name: `Anna ${id}`, city: "Köln", consumer: true, accounts: [] });
    const seen = serve({
      "/api/contractd/customers?q=Anna": { items: [person("A")], next: "cursor" },
      "/api/contractd/customers?q=Anna&after=cursor": { items: [person("B")], next: null },
      "/api/contractd/customers?q=AnnaBerg": { items: [], next: null },
    });
    open("/konten?q=Anna");
    await userEvent.click(await screen.findByRole("button", { name: "Weitere Treffer laden" }));
    expect(await screen.findByText("Anna B")).toBeVisible();
    expect(screen.getByText("Anna A")).toBeVisible();
    expect(screen.queryByRole("button", { name: "Weitere Treffer laden" })).toBeNull();
    await userEvent.type(screen.getByRole("textbox", { name: "Kunden suchen" }), "Berg");
    expect(await screen.findByText("Niemand passt zu „AnnaBerg“.")).toBeVisible();
    expect(seen.filter((path) => path.startsWith("/api/contractd/customers"))).toEqual([
      "/api/contractd/customers?q=Anna",
      "/api/contractd/customers?q=Anna&after=cursor",
      "/api/contractd/customers?q=AnnaBerg",
    ]);
  });

  it("searches from two characters and links each account", async () => {
    serve({
      "/api/contractd/customers": {
        items: [
          {
            id: "c1",
            name: "Erika Mustermann",
            city: "Köln",
            consumer: true,
            accounts: [{ id: "a1", number: "KD-000001" }],
          },
        ],
        next: null,
      },
    });
    open("/konten?q=Mu");
    expect(await screen.findByText("Erika Mustermann")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: /KD-000001/ })).toHaveAttribute("href", "/konten/a1");
  });
});

describe("Eingang", () => {
  it("says so calmly when nothing is open", async () => {
    serve({
      "/api/billd/holds": { items: [], next: null },
      "/api/contractd/status": { service: "contractd", status: "ok", clock: "test", subscribers: [] },
    });
    open("/");
    expect(await screen.findByText(/Nichts offen\./)).toBeInTheDocument();
  });

  it("keeps the billing result when delivery fails and clears the inbox after a successful retry", async () => {
    serve({ "/api/billd/holds": { items: [], next: null } });
    open("/");
    expect(await screen.findByRole("alert")).toHaveTextContent("contractd");
    expect(screen.getByText("Keine Rechnung wartet.")).toBeVisible();
    expect(screen.queryByText(/Nichts offen/)).toBeNull();

    serve({
      "/api/billd/holds": { items: [], next: null },
      "/api/contractd/status": { status: "ok", subscribers: [] },
    });
    await userEvent.click(screen.getByRole("button", { name: "Stand aktualisieren" }));
    expect(await screen.findByText(/Nichts offen/)).toBeVisible();
  });

  it("does not infer an empty subscriber list from degraded delivery health", async () => {
    serve({
      "/api/billd/holds": { items: [], next: null },
      "/api/contractd/status": { status: "degraded", subscribers: [] },
    });
    open("/");
    expect(await screen.findByText(/Zustellstatus ist eingeschränkt/)).toBeVisible();
    expect(screen.queryByText(/Keine Abonnenten|Nichts offen/)).toBeNull();
  });

  it("shows a held month with its fix and a link to the account", async () => {
    serve({
      "/api/billd/holds": {
        items: [
          {
            billing_account: "a1",
            customer_number: "KD-000002",
            name: "Beispiel GmbH",
            period: "2026-10",
            code: "bill.einvoice-invalid",
            rules: ["BR-DE-7"],
            fix: { field: "invoice_email", operation: "POST /billing-accounts/{id}/invoice-email" },
            since: "2026-11-01",
          },
        ],
        next: null,
      },
      "/api/contractd/status": { service: "contractd", status: "ok", clock: "test", subscribers: [] },
    });
    open("/");
    expect(await screen.findByText("Beispiel GmbH")).toBeInTheDocument();
    await userEvent.click(screen.getByText("Nachweis zur Sperre"));
    expect(screen.getByText("invoice_email")).toBeVisible();
    expect(screen.getByRole("button", { name: "E-Mail eintragen" })).toBeInTheDocument();
    expect(screen.getAllByRole("link").some((l) => l.getAttribute("href") === "/konten/a1")).toBe(true);
  });
});

describe("webhook filters", () => {
  it("reads typed event types as filters and shows them short", async () => {
    const { toFilters, summary: short } = await import("../views/Webhooks");
    expect(toFilters("bill.sealed")).toEqual([{ exact: { type: "de.telco.bill.sealed" } }]);
    const both = toFilters("contract, customer.moved");
    expect(both).toEqual([
      { any: [{ prefix: { type: "de.telco.contract." } }, { exact: { type: "de.telco.customer.moved" } }] },
    ]);
    expect(short(both)).toBe("contract.*, customer.moved");
    expect(short([])).toBe("alle Ereignisse");
  });
});

describe("Webhooks", () => {
  const crm = {
    name: "crm",
    url: "https://crm.example/telco",
    filters: [{ prefix: { type: "de.telco.contract." } }],
    owner: "crm",
    configured: false,
    pending: 2,
    attempts: 3,
    last_error: "the endpoint answered 503",
    paused: false,
  };

  it("shows each service's webhooks and whether they arrive", async () => {
    serve({
      "/api/contractd/webhooks": [crm],
      "/api/billd/webhooks": [],
    });
    open("/webhooks");
    expect(await screen.findByText("https://crm.example/telco")).toBeInTheDocument();
    expect(screen.getByText(/Fehler · 2 offen/)).toBeInTheDocument();
    expect(screen.getByText("Zuletzt: the endpoint answered 503")).toBeInTheDocument();
    expect(await screen.findByText("Kein Webhook.")).toBeInTheDocument();
  });

  it("tests one and says what the endpoint answered", async () => {
    const seen = serve({
      "/api/contractd/webhooks": [crm],
      "/api/billd/webhooks": [],
      "/api/contractd/webhooks/crm/test": { delivered: true, status: 204, error: null, ms: 41 },
    });
    open("/webhooks");
    (await screen.findByRole("button", { name: "Testen" })).click();
    expect(await screen.findByText("Test zugestellt: 204 in 41 ms.")).toBeInTheDocument();
    expect(seen).toContain("/api/contractd/webhooks/crm/test");
  });

  it("shows a new webhook's secret once", async () => {
    serve({
      "/api/contractd/webhooks": { name: "crm", secret: "whsec_c2VjcmV0", owner: "desk" },
      "/api/billd/webhooks": [],
    });
    open("/webhooks");
    const [create] = await screen.findAllByRole("button", { name: "Webhook anlegen" });
    create?.click();
    const name = await screen.findByLabelText("Name");
    const user = userEvent.setup();
    await user.type(name, "crm");
    await user.type(screen.getByLabelText("URL"), "https://crm.example/telco");
    await user.click(screen.getByRole("button", { name: "Anlegen" }));
    expect(await screen.findByText("whsec_c2VjcmV0")).toBeInTheDocument();
    expect(screen.getByText(/nur jetzt/)).toBeInTheDocument();
  });
});

describe("Neukunde", () => {
  const quote = {
    plan: "example-fibre@2026-11/glasfaser-1000",
    name: "Glasfaser 1000",
    start: "2026-12-05",
    prices: "gross",
    first: {
      period: "2026-12",
      lines: [
        {
          label: "Bereitstellung",
          amount: "69.99",
          from: "2026-12-05",
          to: "2026-12-05",
          why: ["Einmalig."],
        },
      ],
      net: "80.76",
      vat: "15.34",
      gross: "96.10",
    },
    next: { period: "2027-01", lines: [], net: "25.18", vat: "4.79", gross: "29.97" },
    steps: [
      { from: "2027-01", gross: "29.97" },
      { from: "2027-03", gross: "59.97" },
    ],
    sentence: "Erste Rechnung 96,10 €, danach 29,97 € im Monat, ab März 2027 59,97 €.",
  };
  const edge = {
    "/api/billd/clock": { today: "2026-11-20", kind: "test" },
    "/api/contractd/status": { today: "2026-11-20", clock: "system", subscribers: [] },
    "/api/billd/price-books": [
      {
        reference: "example-fibre@2026-11",
        id: "example-fibre",
        version: "2026-11",
        hash: "h",
        prices: "gross",
      },
    ],
    "/api/billd/price-books/example-fibre@2026-11": {
      reference: "example-fibre@2026-11",
      prices: "gross",
      hash: "h",
      plans: [{ id: "glasfaser-1000", name: "Glasfaser 1000", regular_month: "59.97" }],
      tests: [],
    },
    "/api/billd/quote": quote,
    "/api/contractd/signups": {
      order_reference: "DESK-1",
      probe: false,
      customer: { id: "c" },
      billing_account: { id: "a", number: "KD-000007" },
      contract: {
        id: "k",
        state: "effective",
        start: "2026-11-20",
        initial_term_end: "2028-11-19",
        last_day_to_cancel: "2028-10-19",
      },
      subscriptions: [{ id: "s", plan: "example-fibre@2026-11/glasfaser-1000", state: "ordered" }],
      request_digest: "sha256:x",
    },
  };

  it("requires a tariff choice when several are offered and clears approval on a change", async () => {
    const book = edge["/api/billd/price-books/example-fibre@2026-11"];
    const seen = serve({
      ...edge,
      "/api/billd/price-books/example-fibre@2026-11": {
        ...book,
        plans: [...book.plans, { id: "business", name: "Business", regular_month: "99.00" }],
      },
    });
    open("/neukunde");
    const select = await screen.findByLabelText("Tarif");
    expect(select).toHaveValue("");
    expect(seen.some((url) => url.startsWith("/api/billd/quote"))).toBe(false);
    expect(screen.getByRole("button", { name: "Vertrag anlegen" })).toBeDisabled();
    await userEvent.selectOptions(select, quote.plan);
    expect(await screen.findByText(quote.sentence)).toBeVisible();
    const approval = screen.getByLabelText(/Vertragszusammenfassung heute/);
    await userEvent.click(approval);
    await userEvent.selectOptions(select, `${book.reference}/business`);
    expect(approval).not.toBeChecked();
  });

  it("quotes the plan as it will be billed", async () => {
    serve(edge);
    open("/neukunde");
    expect(await screen.findByText(quote.sentence)).toBeInTheDocument();
    expect(screen.getByText("ab März 2027: 59,97 €")).toBeInTheDocument();
  });

  it("removes the old price and blocks the sale when the new quote fails", async () => {
    const answers: Record<string, unknown> = { ...edge };
    const seen = serve(answers);
    const user = userEvent.setup();
    open("/neukunde");
    await screen.findByText(quote.sentence);
    await user.type(screen.getByLabelText("Name"), "Erika");
    await user.type(screen.getByLabelText("Straße und Hausnummer"), "Weg 1");
    await user.type(screen.getByLabelText("PLZ"), "12345");
    await user.type(screen.getByLabelText("Ort"), "Bonn");
    const submit = screen.getByRole("button", { name: "Vertrag anlegen" });
    expect(submit).toBeEnabled();
    delete answers["/api/billd/quote"];
    fireEvent.change(screen.getByLabelText("Beginn"), { target: { value: "2026-12-21" } });
    await screen.findByRole("alert");
    expect(screen.queryByText(quote.sentence)).toBeNull();
    expect(submit).toBeDisabled();
    expect(seen).not.toContain("/api/contractd/signups");
    answers["/api/billd/quote"] = { ...quote, start: "2026-12-21", sentence: "Erste Rechnung 83,55 €." };
    await user.click(screen.getByRole("button", { name: "Angebot erneut laden" }));
    expect(await screen.findByText("Erste Rechnung 83,55 €.")).toBeInTheDocument();
    expect(submit).toBeEnabled();
  });

  it("retries the exact same sale after a lost reply", async () => {
    const seen = serve(edge);
    const user = userEvent.setup();
    open("/neukunde");
    await user.type(await screen.findByLabelText("Name"), "Erika Mustermann");
    await user.type(screen.getByLabelText("Straße und Hausnummer"), "Hauptstr. 1");
    await user.type(screen.getByLabelText("PLZ"), "12345");
    await user.type(screen.getByLabelText("Ort"), "Musterstadt");
    await screen.findByRole("option", { name: /Glasfaser 1000/ });
    expect(screen.getByLabelText("Beginn")).toHaveValue("2026-11-20");
    expect(screen.getByLabelText(/Vertragszusammenfassung heute/)).not.toBeChecked();
    const send = vi.mocked(fetch);
    const original = send.getMockImplementation();
    if (!original) throw new Error("Missing test edge");
    const bodies: string[] = [];
    send.mockImplementation(async (input, init) => {
      if (input instanceof Request && input.url.endsWith("/signups")) {
        bodies.push(await input.clone().text());
        if (bodies.length === 1) throw new TypeError("network");
      }
      return original(input, init);
    });
    await user.click(screen.getByRole("button", { name: "Vertrag anlegen" }));
    await user.click(await screen.findByRole("button", { name: "Denselben Auftrag erneut senden" }));
    expect(bodies).toHaveLength(2);
    expect(bodies[1]).toBe(bodies[0]);
    expect(await screen.findByText(/ist Kunde KD-000007/)).toBeInTheDocument();
    const request = vi
      .mocked(fetch)
      .mock.calls.map(([input]) => input)
      .find((input): input is Request => input instanceof Request && input.url.endsWith("/signups"));
    const body = await request?.json();
    expect(body.concluded_on).toBe("2026-11-20");
    expect(body.contract).not.toHaveProperty("approved_on");
    expect(seen.filter((p) => p === "/api/contractd/signups")).toHaveLength(1);
  });
});

it("opens a switch receipt and identifies a held source record", async () => {
  const batch = {
    id: "b1",
    source: "switch-west",
    received_on: "2026-10-31",
    plan: "de-1",
    counts: { held: 1 },
  };
  const seen = serve({
    "/api/usaged/voice-batches": [batch],
    "/api/usaged/voice-batches/b1": {
      ...batch,
      rows: [{ row: 2, status: "held", reason: "Anschluss unbekannt" }],
    },
  });
  open("/nutzung");
  await screen.findByText("switch-west");
  expect(seen).not.toContain("/api/usaged/voice-batches/b1");
  await userEvent.click(screen.getByRole("button", { name: "Importzeilen anzeigen" }));
  expect(await screen.findByText("Zeile 2 · Anschluss unbekannt")).toBeInTheDocument();
});

it("opens subscription usage for the selected month with exact units and the assigned invoice", async () => {
  const seen = serve({
    "/api/billd/subscriptions/s1/usage": {
      period: "2026-10",
      next: null,
      records: [
        {
          id: "record-1",
          kind: "calls-mobile",
          quantity: "9007199254740993",
          used_on: "2026-10-31",
          received_on: "2026-11-02",
          bill_id: "b1",
        },
      ],
    },
  });
  open("/anschluesse/s1/nutzung?monat=2026-10");
  expect(await screen.findByText("9.007.199.254.740.993")).toBeVisible();
  expect(screen.getByRole("link", { name: "Rechnung öffnen" })).toHaveAttribute("href", "/rechnungen/b1");
  expect(seen).toContain("/api/billd/subscriptions/s1/usage?period=2026-10");
  expect(screen.getByLabelText("Nutzungsmonat")).toHaveValue("2026-10");
});

it("keeps the server month when paging and starts a fresh list when the month changes", async () => {
  const base = "/api/billd/subscriptions/s1/usage";
  const record = {
    id: "a",
    kind: "calls",
    quantity: "1",
    received_on: "2026-10-10",
    used_on: "2026-10-09",
    bill_id: null,
  };
  const page = { period: "2026-10", next: "a", records: [record] };
  serve({
    [base]: page,
    [`${base}?period=2026-10&after=a`]: {
      ...page,
      next: null,
      records: [{ ...record, id: "second-source" }],
    },
    [`${base}?period=2026-09`]: { period: "2026-09", next: null, records: [] },
  });
  open("/anschluesse/s1/nutzung");
  await userEvent.click(await screen.findByRole("button", { name: "Weitere Nachweise laden" }));
  expect(await screen.findByText("second-source")).toBeVisible();
  fireEvent.change(screen.getByLabelText("Nutzungsmonat"), { target: { value: "2026-09" } });
  expect(await screen.findByText("Für diesen Monat liegt keine Nutzung vor.")).toBeVisible();
  expect(screen.queryByText("second-source")).toBeNull();
});

it("submits bank XML and lets finance inspect older unapplied receipts", async () => {
  const row = { bank_ref: "B-2", booked_on: "2026-11-04", amount: "20.00", reason: "unknown-reference" };
  const seen = serve({
    "/api/accountingd/payment-review": { items: [row], next: "2" },
    "/api/accountingd/payment-review?before=2": { items: [{ ...row, bank_ref: "B-1" }], next: null },
    "/api/accountingd/bank-imports": { matched: 0, review: 0, duplicates: 1, skipped: 0 },
  });
  open("/zahlungen");
  await userEvent.click(await screen.findByRole("button", { name: "Weitere Eingänge laden" }));
  expect(await screen.findByText("B-1")).toBeVisible();
  const submit = screen.getByRole("button", { name: "Zahlungen abgleichen" });
  expect(submit).toBeDisabled();
  const file = new File(["<Document/>"], "statement.xml", { type: "application/xml" });
  await userEvent.upload(screen.getByLabelText(/Kontoauszug/), file);
  await userEvent.click(submit);
  expect(await screen.findByText(/Bereits importiert: 1/)).toBeVisible();
  expect(seen).toContain("/api/accountingd/bank-imports");
});

describe("Kunde löschen", () => {
  const A = "a1";
  const C = "c1";
  const customer = {
    id: C,
    name: "Anna Demo",
    street: "Demoweg 1",
    postcode: "12345",
    city: "Musterstadt",
    country: "DE",
    consumer: true,
    salutation: "sie",
    erased_on: null,
  };
  const answers: Record<string, unknown> = {
    "/api/contractd/status": { status: "ok", today: "2028-12-01", subscribers: [] },
    [`/api/contractd/billing-accounts/${A}`]: {
      id: A,
      number: "KD-000001",
      customer_id: C,
      payment_terms_days: 14,
      invoice_email: null,
      payment_method: "transfer",
      mandate_reference: null,
      iban: null,
    },
    [`/api/contractd/customers/${C}`]: customer,
    [`/api/contractd/billing-accounts/${A}/contracts`]: [],
    [`/api/billd/billing-accounts/${A}/bills`]: [],
    [`/api/billd/billing-accounts/${A}/holds`]: [],
    "/api/contractd/events": { events: [], next: 0 },
    "/api/billd/events": { events: [], next: 0 },
  };

  it("asks for the reference and basis, returns focus, and shows the day of the erasure", async () => {
    const seen = serve(answers);
    open(`/konten/${A}`);
    const erase = await screen.findByRole("button", { name: "Kunde löschen" });
    await userEvent.click(erase);
    expect(await screen.findByRole("dialog", { name: "Kunde löschen" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Grundlage" })).toHaveValue("request");
    expect(screen.getByRole("button", { name: "Endgültig löschen" })).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await waitFor(() => expect(erase).toHaveFocus());

    await userEvent.click(erase);
    await userEvent.type(
      screen.getByRole("textbox", { name: "Referenz der Löschanfrage" }),
      "DSAR-2028-0001",
    );
    answers[`/api/contractd/customers/${C}/erasure`] = { id: "e1", customer: C, erased_on: "2028-12-01" };
    answers[`/api/contractd/customers/${C}`] = {
      ...customer,
      name: null,
      street: null,
      postcode: null,
      city: null,
      erased_on: "2028-12-01",
    };
    await userEvent.click(screen.getByRole("button", { name: "Endgültig löschen" }));
    expect(await screen.findByText(/Gelöscht am 01\.12\.2028/)).toBeInTheDocument();
    expect(seen).toContain(`/api/contractd/customers/${C}/erasure`);
    expect(screen.queryByRole("button", { name: "Kunde löschen" })).not.toBeInTheDocument();
  });
});
