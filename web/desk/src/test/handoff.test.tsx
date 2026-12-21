import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { Handoff } from "../api/types";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());

const bill = {
  id: "m2",
  number: "UE-2026-000002",
  kind: "invoice",
  billing_account_id: "a",
  period: "2026-12",
  sealed_on: "2026-12-01",
  prices: "gross",
  net: "46.19",
  vat: "8.78",
  gross: "54.97",
  sha256: "44355ee0399806",
  content: { charges: [] },
};

const line = {
  subscription: "s1",
  key: "base",
  from: "2026-11-01",
  to: "2026-11-30",
  rate: "19",
} as const;

const handoff: Handoff = {
  id: "h2",
  billing_account: "a",
  customer_number: "K-10001",
  kind: "month",
  reference: "UE-2026-000002",
  bill: "m2",
  state: "accepted",
  blocked: false,
  attempts: 1,
  reason: null,
  created_on: "2026-12-01",
  accepted_on: "2026-12-01",
  net: "50.39",
  vat: "9.58",
  gross: "59.97",
  difference: "-5.00",
  lines: [
    {
      ...line,
      reference: "UE-2026-000002/04/storno/1",
      corrects: "UE-2026-000001/01",
      kind: "correction",
      label: "Storno: Glasfaser 1000",
      prices: "gross",
      amount: "-49.99",
    },
    {
      ...line,
      reference: "UE-2026-000002/04",
      corrects: "UE-2026-000001/01",
      kind: "correction",
      label: "Korrektur November 2026: Glasfaser 2000",
      prices: "gross",
      amount: "54.99",
    },
  ],
};

const refused: Handoff = {
  ...handoff,
  id: "h1",
  state: "refused",
  accepted_on: null,
  reason: "Antwort 422: Das Konto hat keinen Empfänger.",
};
const status = { status: "ok", today: "2026-12-02", subscribers: [] };

it("shows what was handed over for a closed month", async () => {
  const seen = serve({
    "/api/billd/bills/m2": bill,
    "/api/billd/bills/m2/handoff": handoff,
  });
  open("/abrechnungen/m2");
  expect(await screen.findByText("angenommen")).toBeVisible();
  const lines = screen.getByRole("table", { name: "Übergebene Positionen" });
  expect(within(lines).getByText("Storno: Glasfaser 1000")).toBeVisible();
  expect(within(lines).getAllByText(/korrigiert UE-2026-000001\/01/)).toHaveLength(2);
  expect(within(lines).getByText("59,97 €")).toBeVisible();
  expect(within(lines).getByText("54,99 €")).toBeVisible();
  expect(within(lines).getByRole("columnheader", { name: "Mit USt." })).toBeVisible();
  expect(screen.getByText(/lautet auf 54,97 €.*schon früher als Gutschrift/)).toBeVisible();
  expect(seen.some((path) => /html|receivable|payment|billing-accounts/.test(path))).toBe(false);
});

it("lists what the other system refused, says why and sends it again", async () => {
  const answers: Record<string, unknown> = {
    "/api/billd/holds": { items: [], next: null },
    "/api/contractd/status": status,
    "/api/billd/handoffs": {
      connected: true,
      items: [
        refused,
        { ...refused, id: "h3", reference: "UE-2027-000001", state: "waiting", blocked: true, reason: null },
        {
          ...refused,
          id: "h4",
          kind: "holder",
          billing_account: "b",
          reference: "empfaenger/b/2",
          bill: null,
          reason: "Antwort 422: Unzulässiger Text",
          gross: "0.00",
          lines: [],
        },
        {
          ...refused,
          id: "h5",
          kind: "reference",
          billing_account: "c",
          reference: "aufladung/c",
          bill: null,
          reason: "Antwort 422: Doppelte Kennung",
          gross: "0.00",
          lines: [],
        },
      ],
      next: null,
    },
    "/api/billd/handoffs/h1/retry": handoff,
  };
  const seen = serve(answers);
  open("/");
  expect(await screen.findByText("Antwort 422: Das Konto hat keinen Empfänger.")).toBeVisible();
  expect(screen.getByText("3 abgelehnt")).toBeVisible();
  // What only waits stays folded under the one that holds it up.
  expect(screen.getByText("wartet auf die vorige")).not.toBeVisible();
  await userEvent.setup().click(screen.getByText("1 weitere Übergabe wartet darauf"));
  expect(screen.getByText("wartet auf die vorige")).toBeVisible();
  const recipient = screen.getByRole("link", { name: "Rechnungsempfänger" }).closest("li");
  expect(recipient).toHaveTextContent("gehen dann von selbst hinaus");
  expect(recipient).not.toHaveTextContent("€");
  const reference = screen.getByRole("link", { name: "Verwendungszweck für Aufladungen" }).closest("li");
  expect(reference).toHaveTextContent("Erfassen Sie sie beim Guthaben");
  expect(reference).not.toHaveTextContent("€");
  expect(screen.queryByText(/Nichts offen/)).toBeNull();
  answers["/api/billd/handoffs"] = { connected: true, items: [], next: null };
  await userEvent
    .setup()
    .click(screen.getAllByRole("button", { name: "Erneut übergeben" })[0] as HTMLElement);
  expect(await screen.findByText(/Nichts offen/)).toBeVisible();
  expect(screen.queryByText("Übergaben an das Kontosystem")).toBeNull();
  expect(seen).toContain("/api/billd/handoffs/h1/retry");
});

it("says that nothing leaves while no account system is connected", async () => {
  serve({
    "/api/billd/holds": { items: [], next: null },
    "/api/contractd/status": status,
    "/api/billd/handoffs": { connected: false, items: [], next: null },
  });
  open("/");
  expect(await screen.findByText(/Es ist kein Kontosystem verbunden/)).toBeVisible();
  expect(screen.queryByText(/Nichts offen/)).toBeNull();
});
