import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());

const bill = {
  id: "latest",
  number: "RE-2",
  kind: "invoice",
  billing_account_id: "a",
  period: "2026-11",
  content: { charges: [] },
};

it("starts on the invoice, stops a running investigation and keeps the source accessible", async () => {
  const methods: string[] = [];
  vi.stubGlobal("fetch", async (input: Request | string) => {
    const url = new URL(typeof input === "string" ? input : input.url, "http://localhost");
    if (url.pathname === "/api/agentd/investigations/latest") {
      const method = typeof input === "string" ? "GET" : input.method;
      methods.push(method);
      return Response.json({
        status: method === "PUT" ? "running" : method === "DELETE" ? "cancelled" : "ready",
        evidence: {
          current: "latest",
          number: "RE-2",
          previous: "prior",
          previous_number: "RE-1",
          prices: "gross",
          gross_delta: "5.00",
          reconciliation: {
            previous_gross: "9007199254740992.12",
            current_gross: "9007199254740997.12",
            position_delta: "5.00",
            additional_vat_delta: null,
          },
          changes: [
            {
              label: "Grundpreis",
              before: "10.00",
              after: "15.00",
              delta: "5.00",
              old_lines: [1],
              new_lines: [1],
            },
          ],
        },
      });
    }
    if (url.pathname.includes("/settlements/")) return Response.json({ payments: [], outstanding: "0.00" });
    if (url.pathname.endsWith("/html")) return new Response("<p>Rechnung</p>");
    if (url.pathname.endsWith("/bills/latest")) return Response.json(bill);
    return Response.json(url.pathname.endsWith("/bills") ? [bill] : { today: "2026-11-24" });
  });
  open("/rechnungen/latest");
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Abweichung untersuchen" }));
  await user.click(await screen.findByRole("button", { name: "Untersuchung stoppen" }));
  expect(await screen.findByText("Untersuchung beendet.")).toBeVisible();
  expect(screen.getByRole("table", { name: /Bruttodifferenz \+5,00/ })).toBeVisible();
  expect(screen.getByText(/9\.007\.199\.254\.740\.997,12/)).toBeVisible();
  expect(screen.queryByRole("rowheader", { name: "Umsatzsteuer" })).toBeNull();
  await user.click(screen.getByText("Rechnungen und Prüffälle"));
  expect(screen.getByRole("link", { name: "RE-1" })).toHaveAttribute("href", "/rechnungen/prior");
  expect(methods).toEqual(["GET", "PUT", "DELETE"]);
});

it("shows a VAT-only change before any inference", async () => {
  const seen = serve({
    "/api/billd/bills/latest": bill,
    "/api/billd/billing-accounts/a/bills": [bill],
    "/api/billd/bills/latest/html": { text: "<p>Rechnung</p>" },
    "/api/agentd/investigations/latest": {
      status: "tax-only",
      evidence: {
        current: "latest",
        number: "RE-2",
        previous: "prior",
        previous_number: "RE-1",
        prices: "net",
        gross_delta: "-0.30",
        changes: [],
        reconciliation: {
          previous_gross: "11.90",
          current_gross: "11.60",
          position_delta: "0.00",
          additional_vat_delta: "-0.30",
        },
      },
    },
  });
  open("/rechnungen/latest");
  expect(await screen.findByRole("table", { name: /Bruttodifferenz -0,30/ })).toBeVisible();
  expect(screen.getByRole("row", { name: /Umsatzsteuer -0,30/ })).toBeVisible();
  expect(screen.queryByRole("button", { name: "Abweichung untersuchen" })).toBeNull();
  expect(seen.filter((p) => p.startsWith("/api/agentd/"))).toEqual(["/api/agentd/investigations/latest"]);
});
