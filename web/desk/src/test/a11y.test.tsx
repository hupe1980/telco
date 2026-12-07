/**
 * Accessibility: axe over every Desk view and over the sample bill page, zero violations.
 * jsdom has no layout, so colour contrast is checked in the browser screenshots, not here.
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { visit } from "./appointments";
import { open, serve } from "./edge";

const A = "01a1f9e3-0000-7000-8000-000000000001";
const C = "01a1f9e3-0000-7000-8000-000000000002";
const B = "01a1f9e3-0000-7000-8000-000000000003";
const bill = {
  id: B,
  billing_account_id: A,
  period: "2026-10",
  number: "RE-2026-000001",
  kind: "invoice",
  cites: null,
  reason: null,
  sealed_on: "2026-11-02",
  prices: "gross",
  net: "80.76",
  vat: "15.34",
  gross: "96.10",
  sha256: "44355ee0399806",
  content: {
    charges: Array.from({ length: 2 }, () => ({ kind: "usage", subscription: "s1", month: "2026-09" })),
  },
};
const fibre = "example-fibre@2026-11";
const HOOKS = [
  {
    name: "billd",
    url: "http://billd:9402/inbox",
    filters: [],
    owner: null,
    configured: true,
    pending: 0,
    attempts: 0,
    last_error: null,
    paused: false,
  },
  {
    name: "crm",
    url: "https://crm.example/telco",
    filters: [{ prefix: { type: "de.telco.contract." } }],
    owner: "crm",
    configured: false,
    pending: 2,
    attempts: 3,
    last_error: "the endpoint answered 503",
    paused: false,
  },
];
const EDGE = {
  "/api/billd/mobile-holds": {
    cohort: "2026-11-01",
    received_records: 0,
    held_records: 0,
    oldest_held_on: null,
    held_quantities: { bytes: "0", seconds: "0", messages: "0" },
    holds: [],
    next: null,
  },
  "/api/contractd/outage-cases": {
    cases: [{ id: B, reported_on: "2026-11-02", subscription: C, state: "reported", owner: "Netzbetrieb" }],
    next: null,
  },
  [`/api/contractd/outage-cases/${B}`]: {
    id: B,
    reported_on: "2026-11-02",
    subscription: C,
    account: A,
    state: "review",
    revision: 1,
    claim: { id: C, received_on: "2026-11-03" },
    claims: [{ id: C, received_on: "2026-11-03" }],
    owner: "Netzbetrieb",
    observations: [],
  },
  "/api/contractd/appointment-cases": [visit],
  [`/api/contractd/appointment-cases/${visit.id}`]: visit,
  "/api/accountingd/payment-review": { items: [], next: null },
  [`/api/accountingd/settlements/${B}`]: {
    gross: "96.10",
    open: "76.10",
    credits: "0.00",
    paid: "20.00",
    payments: [],
  },
  "/api/billd/subscriptions/s1/usage": {
    period: "2026-10",
    records: [
      {
        id: "source-42",
        kind: "calls-mobile",
        used_on: "2026-10-01",
        received_on: "2026-10-02",
        quantity: "61",
        bill_id: B,
      },
    ],
    next: null,
  },
  "/api/usaged/voice-batches": [
    { id: B, source: "switch-east", received_on: "2026-10-31", plan: "de-1", counts: { held: 1 } },
  ],
  "/api/billd/quote": {
    plan: "example-fibre@2026-11/glasfaser-1000",
    name: "Glasfaser 1000",
    start: "2026-11-02",
    prices: "gross",
    first: {
      period: "2026-11",
      lines: [
        {
          label: "Glasfaser 1000",
          amount: "49.99",
          from: "2026-11-02",
          to: "2026-11-30",
          why: ["Monatspreis."],
        },
      ],
      net: "1",
      vat: "1",
      gross: "49.99",
    },
    next: { period: "2026-12", lines: [], net: "1", vat: "1", gross: "59.97" },
    steps: [{ from: "2026-12", gross: "59.97" }],
    sentence: "Erste Rechnung 49,99 €, danach 59,97 € im Monat.",
  },
  "/api/contractd/carrier-orders": [
    {
      subscription: C,
      carrier: "north",
      customer_number: "4711",
      reference: "SB-2027-0001",
      requested_for: "2027-03-01",
      acknowledged: true,
      confirmed_for: "2027-03-21",
      completed_on: "2027-03-22",
      cancelled_on: null,
    },
  ],
  "/api/contractd/webhooks": HOOKS,
  "/api/billd/webhooks": [],
  "/api/billd/clock": { today: "2026-11-02", kind: "test" },
  "/api/usaged/clock": { today: "2026-11-02", kind: "test" },
  "/api/chargingd/clock": { today: "2026-11-02", kind: "test" },
  "/api/accountingd/clock": { today: "2026-11-02", kind: "test" },
  "/api/contractd/clock": { today: "2026-11-02", kind: "test" },
  "/api/billd/holds": {
    items: [
      {
        billing_account: A,
        customer_number: "KD-000004",
        name: "Stadtverwaltung Musterstadt",
        period: "2026-10",
        code: "bill.einvoice-invalid",
        rules: ["PEPPOL-EN16931-R010"],
        fix: { field: "invoice_email", operation: "POST /billing-accounts/…/invoice-email (contractd)" },
        since: "2026-11-02",
      },
    ],
    next: null,
  },
  "/api/contractd/status": {
    today: "2026-11-02",
    service: "contractd",
    status: "ok",
    clock: "test",
    subscribers: [{ subscriber: "billd", pending: 0, attempts: 0, last_error: null, paused: false }],
  },
  "/api/contractd/customers": {
    items: [
      {
        id: C,
        name: "Anna Demo",
        city: "Musterstadt",
        consumer: true,
        accounts: [{ id: A, number: "KD-000001" }],
      },
    ],
    next: null,
  },
  [`/api/contractd/billing-accounts/${A}`]: {
    id: A,
    number: "KD-000001",
    customer_id: C,
    payment_terms_days: 14,
    vat_id: null,
    buyer_reference: null,
    invoice_email: null,
    payment_method: "transfer",
    mandate_reference: null,
    iban: null,
  },
  [`/api/contractd/customers/${C}`]: {
    id: C,
    name: "Anna Demo",
    street: "Demoweg 1",
    postcode: "12345",
    city: "Musterstadt",
    country: "DE",
    consumer: true,
    salutation: "sie",
    erased_on: null,
  },
  [`/api/contractd/billing-accounts/${A}/contracts`]: [
    {
      id: "k1",
      consumer: true,
      start_on: "2026-10-01",
      initial_months: 24,
      notice_months: 1,
      renews: true,
      state: "effective",
      termination_effective_on: null,
      ended_on: null,
      initial_term_end: "2028-09-30",
      last_day_to_cancel: "2028-08-31",
      renewed: false,
      subscriptions: [{ id: "s1", product: "Glasfaser", state: "active" }],
    },
  ],
  [`/api/billd/billing-accounts/${A}/bills`]: [bill],
  [`/api/billd/billing-accounts/${A}/holds`]: [],
  "/api/contractd/events": { events: [], next: 0 },
  "/api/billd/events": { events: [], next: 0 },
  [`/api/billd/bills/${B}`]: bill,
  [`/api/billd/bills/${B}/html`]: {
    text: "<!DOCTYPE html><html lang=de><title>Rechnung</title><h1>96,10 €</h1>",
  },
  "/api/billd/price-books": [
    { reference: fibre, id: "example-fibre", version: "2026-11", hash: "sha256:f262", prices: "gross" },
    {
      reference: "example-fibre@2027-04",
      id: "example-fibre",
      version: "2027-04",
      hash: "sha256:0fd0",
      prices: "gross",
    },
  ],
  [`/api/billd/price-books/${fibre}`]: {
    reference: fibre,
    prices: "gross",
    hash: "sha256:f262",
    plans: [{ id: "glasfaser-1000", name: "Glasfaser 1000", regular_month: "59.97" }],
    tests: [
      { name: "first-month", passed: true, diffs: [] },
      { name: "second-month", passed: false, diffs: ["gross: expected 32,44 €, got 35,44 €"] },
    ],
  },
  "/api/billd/price-books/diff": {
    old: "example-fibre@2027-04",
    new: fibre,
    plans_added: [],
    plans_removed: [],
    cases: [
      {
        name: "Glasfaser 1000 · regulärer Monat",
        plan: "glasfaser-1000",
        period: "2026-11",
        old: { outcome: "gross", amount: "62.97" },
        new: { outcome: "gross", amount: "59.97" },
        delta: "-3.00",
      },
    ],
  },
};

/** axe over `node`; every violation named with its targets. */
async function violations(node: Element | Document) {
  // The bill frame's own page is checked below; axe cannot enter a jsdom frame.
  const result = await axe.run(node as Element, {
    iframes: false,
    rules: { "color-contrast": { enabled: false } },
  });
  return result.violations.map(
    (v) => `${v.id}: ${v.help} — ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`,
  );
}

afterEach(() => vi.unstubAllGlobals());

describe("every Desk view has no axe violation", () => {
  const views: [string, string, RegExp][] = [
    ["Eingang", "/", /Stadtverwaltung Musterstadt/],
    ["Konten", "/konten?q=Anna", /Anna Demo/],
    ["Konto", `/konten/${A}`, /RE-2026-000001/],
    ["Rechnung", `/rechnungen/${B}`, /Fakten/],
    ["Zeitreise", "/zeitreise", /Heute ist/],
    ["Anschlussnutzung", "/anschluesse/s1/nutzung", /source-42/],
    ["Mobilfunk", "/mobilfunk", /Keine offenen Zuordnungen/],
    ["Gesprächsimporte", "/nutzung", /switch-east/],
    ["Umstieg", "/umstieg", /Lokalen JSON-Bericht/],
    ["Zahlungen", "/zahlungen", /Alle Zahlungseingänge sind zugeordnet/],
    ["Störungsfälle", "/stoerungen", /Ausfall vom/],
    ["Störungsfall", `/stoerungen/${B}`, /Prüfung speichern/],
    ["Terminfälle", "/terminfaelle", /Vertragsauskunft Glasfaser 60/],
    ["Terminfall eröffnen", "/terminfaelle/neu", /Vertraglicher Monatspreis/],
    ["Terminfall", `/terminfaelle/${visit.id}`, /Entscheidung festhalten/],
    ["Netz", "/netz", /22.03.2027.*ERLM/],
    ["Webhooks", "/webhooks", /crm\.example/],
    ["Neukunde", "/neukunde", /danach 59,97 €/],
    ["Preisbücher", "/preisbuch", /example-fibre/],
    ["Preisbuch", `/preisbuch/${fibre}?gegen=example-fibre@2027-04`, /ändern sich|Keine Rechnung/],
  ];
  for (const [name, path, ready] of views) {
    it(name, async () => {
      serve(EDGE);
      const { container } = open(path);
      expect((await screen.findAllByText(ready)).length).toBeGreaterThan(0);
      expect(await violations(container)).toEqual([]);
    });
  }
});

describe("the bill page", () => {
  it("downloads the partner representation for the selected sealed bill", async () => {
    serve(EDGE);
    open(`/rechnungen/${B}`);
    const actions = await screen.findByText("Weitere Aktionen");
    expect(actions.closest("details")).not.toHaveAttribute("open");
    expect(screen.getByRole("link", { name: "PDF herunterladen" })).toBeVisible();
    await userEvent.click(actions);
    const link = await screen.findByRole("link", { name: "TMF-Rechnungsdaten (JSON)" });
    expect(link).toHaveAttribute("href", `/api/billd/tmf-api/customerBillManagement/v5/customerBill/${B}`);
    expect(link).toHaveAttribute("download", "RE-2026-000001.tmf.json");
    const replay = screen.getByRole("link", { name: "Tarifprüffall (JSON)" });
    expect(replay).toHaveAttribute("href", `/api/billd/bill-replays/${B}`);
    expect(replay).toHaveAttribute("download", "RE-2026-000001.replay.json");
    expect(screen.getByRole("link", { name: /September 2026.*Anschluss s1/ })).toHaveAttribute(
      "href",
      "/anschluesse/s1/nutzung?monat=2026-09",
    );
  });

  it("requires a known cancellation status before offering a reversal", async () => {
    const answers: Record<string, unknown> = { ...EDGE };
    delete answers[`/api/billd/billing-accounts/${A}/bills`];
    serve(answers);
    open(`/rechnungen/${B}`);
    await userEvent.click(await screen.findByText("Weitere Aktionen"));
    expect(await screen.findByRole("button", { name: "Stornostatus erneut prüfen" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "Stornieren" })).toBeNull();
    serve(EDGE);
    await userEvent.click(screen.getByRole("button", { name: "Stornostatus erneut prüfen" }));
    expect(await screen.findByRole("button", { name: "Stornieren" })).toBeVisible();
  });

  it("as billd serves it has no axe violation", async () => {
    const html = readFileSync(resolve(process.cwd(), "../../samples/consumer.html"), "utf8");
    document.open();
    document.write(html);
    document.close();
    expect(await violations(document)).toEqual([]);
  });
});
