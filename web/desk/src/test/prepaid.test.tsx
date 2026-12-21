import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { Guthaben } from "../views/Guthaben";

afterEach(() => vi.unstubAllGlobals());

it("enters a payment once and distinguishes a requested release from confirmation", async () => {
  const account = "00000000-0000-4000-8000-000000000041";
  const writes: unknown[] = [];
  vi.stubGlobal("fetch", async (req: Request) => {
    if (req.method === "POST") {
      writes.push(await req.json());
      return Response.json({});
    }
    return Response.json({
      account,
      available_cents: writes.length ? 2100 : 1500,
      spent_cents: 500,
      cap_cents: 600,
      shortfall_cents: 0,
      rf: "RF00",
      business_date: "2026-11-04",
      movements: [],
      restriction: { status: "pending", action: "release", last_confirmed_action: "restrict" },
    });
  });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Guthaben account={account} subscriptions={[]} />
    </QueryClientProvider>,
  );
  const user = userEvent.setup();
  expect(await screen.findByText(/Netzauftrag · Freigabe · Bestätigung ausstehend/)).toBeVisible();
  expect(screen.getByRole("link", { name: "Guthabenauszug ansehen" })).toHaveAttribute(
    "href",
    `/api/chargingd/prepaid/wallets/${account}/html`,
  );
  await user.click(screen.getByText("Aufladung erfassen"));
  expect(screen.getByRole("button", { name: "Aufladen" })).toBeDisabled();
  await user.type(screen.getByLabelText("Zahlung (Kennung im Kontosystem)"), "za-4711");
  await user.type(screen.getByLabelText("Betrag in Euro"), "6,00");
  expect(screen.getByLabelText("Eingegangen am")).toHaveValue("2026-11-04");
  await user.click(screen.getByRole("button", { name: /6,00.*aufladen/ }));
  await screen.findByText("Aufladung erfasst.");
  expect(writes).toEqual([{ account, payment: "za-4711", amount_cents: 600, date: "2026-11-04" }]);
  expect(screen.getByText(/21,00/)).toBeVisible();
  await user.click(screen.getByText("Monatslimit ändern"));
  await user.type(screen.getByLabelText("Neues Monatslimit in Euro"), "4,99");
  expect(screen.getByRole("button", { name: "Limit speichern" })).toBeDisabled();
  await user.type(screen.getByLabelText("Grund der Änderung"), "Auf Kundenwunsch");
  await user.click(screen.getByRole("button", { name: "Limit speichern" }));
  await screen.findByText("Monatslimit gespeichert.");
  expect(writes[1]).toMatchObject({
    account,
    date: "2026-11-04",
    cap_cents: 499,
    reason: "Auf Kundenwunsch",
    id: expect.any(String),
  });
});

it("closes the displayed shortfall using the review identity and the business date", async () => {
  const account = "00000000-0000-4000-8000-000000000041";
  const review = "00000000-0000-4000-8000-000000000099";
  const writes: unknown[] = [];
  vi.stubGlobal("fetch", async (req: Request) => {
    if (req.method === "POST") {
      expect(new URL(req.url).pathname).toBe("/api/chargingd/prepaid/shortfall-resolutions");
      writes.push(await req.json());
      return Response.json({});
    }
    return Response.json({
      account,
      business_date: "2026-11-05",
      available_cents: 0,
      spent_cents: 180,
      cap_cents: 500,
      shortfall_cents: writes.length ? 0 : 180,
      shortfall_review: writes.length ? null : review,
      rf: "RF00",
      restriction: null,
      movements: [],
    });
  });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Guthaben account={account} subscriptions={[]} />
    </QueryClientProvider>,
  );
  const user = userEvent.setup();
  await user.click(await screen.findByText("Fehlbetrag klären"));
  expect(screen.getByRole("button", { name: "Prüfung abschließen" })).toBeDisabled();
  await user.type(screen.getByLabelText("Ergebnis der Prüfung"), "Bankbeleg abgeglichen");
  await user.click(screen.getByRole("button", { name: "Prüfung abschließen" }));
  await screen.findByText("Prüfung abgeschlossen.");
  expect(writes).toEqual([
    { account, id: review, date: "2026-11-05", shortfall_cents: 180, reason: "Bankbeleg abgeglichen" },
  ]);
  expect(screen.queryByText("Fehlbetrag klären")).toBeNull();
});
