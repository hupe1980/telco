import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { afterEach, expect, it, vi } from "vitest";
import { OnlineAbrechnung } from "../views/OnlineAbrechnung";

afterEach(() => vi.unstubAllGlobals());

it("traces a reserved API session to its booked report and the conflicting mediation copy", async () => {
  const row = {
    id: "session-a",
    day: "2026-11-04",
    rating_group: 7,
    unit: "count",
    status: "grace",
    reported_units: 112,
    used_units: 110,
    granted_units: 120,
    held_cents: 200,
  };
  vi.stubGlobal("fetch", async (req: Request) => {
    const path = new URL(req.url).pathname;
    if (path.endsWith("/charging-metrics")) return Response.json({ month: "2026-11", channels: [] });
    if (path.endsWith("/reconciliation"))
      return Response.json({
        matched: 0,
        conflicting: 1,
        unmatched: 0,
        pending_reports: 0,
        missing_copies: 0,
        entries: [
          {
            id: 1,
            status: "conflicting",
            kind: "api-call",
            used_on: row.day,
            quantity: 111,
            channel: "api",
            source: "gateway",
            record_key: "cdr-1",
            report: "report-a",
          },
        ],
        next: null,
      });
    if (path.endsWith("/session-a"))
      return Response.json({
        ...row,
        subscription: "subscription-a",
        book: "example-api",
        plan: "prepaid-api",
        valid_until: 1793790000,
        grace_until: 1793793600,
        history: [
          {
            sequence: 1,
            operation: "update",
            used_units: 110,
            granted_units: 10,
            settled_cents: 100,
            funded_cents: 80,
            excess_cents: 20,
            journal: "journal-a",
            report_id: "report-a",
            correlation: "reported",
          },
        ],
        next: null,
      });
    return Response.json({ sessions: [row], next: null });
  });
  const { container } = render(
    <QueryClientProvider client={new QueryClient()}>
      <OnlineAbrechnung />
    </QueryClientProvider>,
  );
  const user = userEvent.setup();
  expect(await screen.findByText("Nachmeldefrist")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Verlauf und Belege öffnen" }));
  expect(await screen.findByText("journal-a")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Vermittlungsdaten abgleichen" }));
  expect(await screen.findByText("Widerspruch prüfen")).toBeVisible();
  expect(screen.getAllByText("report-a")).toHaveLength(2);
  expect((await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).violations).toEqual(
    [],
  );
});
