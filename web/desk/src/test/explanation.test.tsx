import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());

const bill = {
  id: "latest",
  number: "UE-2026-000002",
  kind: "invoice",
  billing_account_id: "a",
  period: "2026-10",
  content: { charges: [] },
};

const rule = {
  type: "rule",
  book: "example-fibre@2026-11",
  fingerprint: "sha256:abc",
  rule: "plan.glasfaser-1000.recurring.base",
};

const explanation = {
  number: "UE-2026-000002",
  lines: [
    {
      line: 1,
      item: "base",
      kind: "recurring",
      label: "Glasfaser 1000",
      amount: "43.54",
      from: "2026-10-05",
      to: "2026-10-31",
      verdict: { status: "confirmed" },
      claims: [
        {
          kind: "price",
          values: { amount: "43.54" },
          cites: [rule],
          text: "„Glasfaser 1000“ kostet 43,54 €.",
        },
        {
          kind: "proration",
          values: { active: "27", of: "31" },
          cites: [{ type: "contract", subscription: "s1", event: "start", date: "2026-10-05" }],
          text: "Anteilig für 27 von 31 Tagen, weil der Vertrag am 05.10.2026 beginnt.",
        },
      ],
    },
    {
      line: 2,
      item: "router",
      kind: "recurring",
      label: "Router",
      amount: "4.35",
      from: "2026-10-05",
      to: "2026-10-31",
      verdict: { status: "unknown", missing: { reason: "fingerprint", reference: "example-fibre@2026-11" } },
      claims: [],
    },
  ],
};

const comparison = {
  current: "latest",
  number: "UE-2026-000002",
  previous: "prior",
  previous_number: "UE-2026-000001",
  seal: "a",
  previous_seal: "b",
  prices: "gross",
  gross_delta: "30.00",
  refusal: null,
  reconciliation: {
    previous_gross: "29.97",
    current_gross: "59.97",
    position_delta: "30.00",
    additional_vat_delta: null,
  },
  changes: [
    {
      kind: "discount",
      label: "Aktionsrabatt",
      before: "-30.00",
      after: "0.00",
      delta: "30.00",
      old_lines: [4],
      new_lines: [],
      cause: "discount-ended",
      why: "Der Rabatt ist nach seinem letzten Monat ausgelaufen.",
    },
  ],
};

const base = {
  "/api/billd/bills/latest": bill,
  "/api/billd/billing-accounts/a/bills": [bill],
  "/api/billd/bills/latest/explanation": explanation,
  "/api/billd/bills/latest/comparison": comparison,
};

it("answers „Warum?“ per line with evidence, and never guesses an unconfirmed one", async () => {
  const seen = serve(base);
  open("/abrechnungen/latest");
  const lines = await screen.findByRole("list", { name: "Abgerechnete Positionen" });
  expect(screen.getByText("1 von 2 nachgerechnet")).toBeVisible();
  const user = userEvent.setup();
  await user.click(within(lines).getByText("Glasfaser 1000"));
  expect(screen.getByText(/27 von 31 Tagen/)).toBeVisible();
  expect(screen.getByText("Tarif example-fibre@2026-11")).toBeVisible();
  expect(screen.getByText("Vertragsbeginn 05.10.2026")).toBeVisible();
  await user.click(within(lines).getByText("Router"));
  expect(screen.getByText(/weicht vom versiegelten Stand ab/)).toBeVisible();
  // The comparison is the rules' answer; no model is involved.
  expect(screen.getByText("Der Rabatt ist nach seinem letzten Monat ausgelaufen.")).toBeVisible();
  expect(screen.getByRole("table", { name: /Bruttodifferenz \+30,00/ })).toBeVisible();
  expect(seen.filter((p) => p.startsWith("/api/agentd/") && !p.includes("/drafts/"))).toEqual([]);
});

it("keeps the opened line in the address, so a link shows the same answer", async () => {
  serve(base);
  open("/abrechnungen/latest?warum=1");
  const lines = await screen.findByRole("list", { name: "Abgerechnete Positionen" });
  const evidence = within(lines).getByText(/Anteilig für 27 von 31 Tagen/);
  expect(evidence).toBeVisible();
  await userEvent.click(within(lines).getByText("Glasfaser 1000"));
  await vi.waitFor(() => expect(evidence).not.toBeVisible());
});

it("shows an AI draft only as a labelled, checked draft to copy", async () => {
  let state: Record<string, unknown> = { status: "ready", briefing: explanation.lines[0] };
  serve(base);
  const rest = globalThis.fetch;
  vi.stubGlobal("fetch", async (input: Request | string) => {
    const request = typeof input === "string" ? new Request(new URL(input, "http://desk.test")) : input;
    if (new URL(request.url).pathname !== "/api/agentd/drafts/latest/1") return rest(input);
    if (request.method === "PUT")
      state = {
        status: "completed",
        draft: "Ihr Vertrag begann am 05.10.2026; berechnet sind 27 von 31 Tagen.",
        briefing: explanation.lines[0],
      };
    return Response.json(state);
  });
  open("/abrechnungen/latest");
  const user = userEvent.setup();
  const lines = await screen.findByRole("list", { name: "Abgerechnete Positionen" });
  await user.click(within(lines).getByText("Glasfaser 1000"));
  await user.click(await screen.findByRole("button", { name: "Antwort entwerfen (KI)" }));
  expect(await screen.findByText(/KI-Entwurf, von niemandem geprüft/)).toBeVisible();
  expect(screen.getByRole("button", { name: "Entwurf kopieren" })).toBeVisible();
  expect(screen.queryByRole("button", { name: /senden/i })).toBeNull();
});

it("withholds a draft that names a number the briefing does not hold", async () => {
  serve({
    ...base,
    "/api/agentd/drafts/latest/1": { status: "withheld", value: "28", briefing: explanation.lines[0] },
  });
  open("/abrechnungen/latest");
  const user = userEvent.setup();
  const lines = await screen.findByRole("list", { name: "Abgerechnete Positionen" });
  await user.click(within(lines).getByText("Glasfaser 1000"));
  expect(await screen.findByText(/Die Zahl „28“ steht nicht in der Begründung/)).toBeVisible();
});

it("shows no draft control when no drafter is configured", async () => {
  serve(base);
  open("/abrechnungen/latest");
  const user = userEvent.setup();
  const lines = await screen.findByRole("list", { name: "Abgerechnete Positionen" });
  await user.click(within(lines).getByText("Glasfaser 1000"));
  expect(await screen.findByText(/27 von 31 Tagen/)).toBeVisible();
  expect(screen.queryByRole("button", { name: "Antwort entwerfen (KI)" })).toBeNull();
});
