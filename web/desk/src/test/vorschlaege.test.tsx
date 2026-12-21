import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { afterEach, expect, it, vi } from "vitest";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());
it("requires consent for a plan change and distinguishes approval from execution", async () => {
  const writes: unknown[] = [];
  const row = {
    id: "123",
    contact_id: "fall",
    account: "konto",
    status: "pending",
    reason: "Kundenwunsch",
    proposer: "Assistent",
    action: { kind: "plan-switch", subscription: "anschluss", plan: "Faser 300", from: "2026-12-01" },
    evidence: { current: { plan: "Faser 100" }, quote: { sentence: "Monatlich 35,00 €." } },
    created_on: "2026-11-23",
    expires_on: "2026-11-30",
  };
  vi.stubGlobal("fetch", async (req: Request) => {
    if (req.method === "PUT") {
      writes.push(await req.json());
      row.status = "approved";
      return Response.json(row);
    }
    if (req.url.endsWith("/agent/proposals/123")) return Response.json(row);
    if (req.url.includes("contact-metrics"))
      return Response.json({
        month: "2026-11",
        follow_up_days: 7,
        eligible: 5,
        confirmed_self_service: 1,
        self_service_percent: 20,
        handoffs: 2,
        human_decisions: 1,
        unresolved: 3,
        reopened: 1,
        awaiting_follow_up: 0,
      });
    if (req.url.includes("/agent/proposals?")) {
      const pendingOnly = new URL(req.url).searchParams.get("pending_only") === "true";
      return Response.json(pendingOnly && row.status !== "pending" ? [] : [row]);
    }
    return Response.json({ today: "2026-11-24", kind: "test" });
  });
  const { container } = open("/vorschlaege");
  const link = await screen.findByRole("link", { name: /Tarifwechsel.*Kundenwunsch/ });
  expect(link).toHaveAttribute("href", "/vorschlaege/123");
  expect(screen.queryByLabelText("Entscheidungsgrund")).toBeNull();
  await userEvent.click(link);
  await screen.findByText("Monatlich 35,00 €.");
  expect((await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).violations).toEqual(
    [],
  );
  const user = userEvent.setup();
  await user.type(screen.getByLabelText("Entscheidungsgrund"), "Auftrag geprüft");
  expect(screen.getByRole("button", { name: /freigeben/i })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Ablehnen" })).toBeEnabled();
  await user.type(screen.getByLabelText("Nachweis der Kundenzustimmung"), "Auftrag-12");
  await user.click(screen.getByRole("button", { name: /freigeben/i }));
  expect((await screen.findAllByText("Freigegeben · Ausführung ausstehend")).length).toBeGreaterThan(0);
  await user.click(screen.getByRole("link", { name: "Zur Prüfliste" }));
  expect(await screen.findByText("Kein Vorschlag wartet auf eine Entscheidung.")).toBeVisible();
  await user.click(screen.getByRole("link", { name: "Alle" }));
  const archived = await screen.findByRole("link", { name: /Tarifwechsel.*Ausführung ausstehend/ });
  await user.click(archived);
  const back = await screen.findByRole("link", { name: "Zur Prüfliste" });
  expect(back).toHaveAttribute("href", "/vorschlaege?ansicht=alle");
  await user.click(back);
  expect(await screen.findByRole("link", { name: /Tarifwechsel.*Ausführung ausstehend/ })).toBeVisible();
  expect(writes).toEqual([
    { decision: "approve", reason: "Auftrag geprüft", consent_reference: "Auftrag-12" },
  ]);
});

it("opens a retained reply directly and traces its figure to the sealed bill", async () => {
  const text = "Die Rechnung beträgt 21,00 €.";
  const id = "review-3005";
  const seen = serve({
    [`/api/billd/agent/proposals/${id}`]: {
      id,
      status: "completed",
      account: "a",
      contact_id: "c",
      reason: "Rechnung erläutern",
      proposer: "Service",
      decider: "Prüfer",
      decision_reason: "Geprüft",
      created_on: "2026-11-20",
      expires_on: "2026-11-27",
      action: { kind: "dispute-answer", answer_id: "r" },
      evidence: {
        recipient: "demo@example.test",
        answer: {
          text,
          source: { kind: "bill", system: "billd", bill: "b", number: "UE-2026-000042", sha256: "abc" },
          sentences: [{ text, evidence: "e", fact: { field: "total", value: "21.00", unit: "eur" } }],
        },
      },
      receipt: { reference: "mail-42" },
    },
  });
  open(`/vorschlaege/${id}`);
  expect(await screen.findByText("mail-42", { selector: "code" })).toBeVisible();
  await userEvent.click(screen.getByText("Quellen und geprüfte Angaben"));
  expect(screen.getByRole("link", { name: "Abrechnung UE-2026-000042 öffnen" })).toHaveAttribute(
    "href",
    "/abrechnungen/b",
  );
  expect(screen.getByText("21.00 eur")).toBeVisible();
  expect(screen.queryByRole("button", { name: /freigeben/i })).toBeNull();
  expect(seen.some((path) => path.includes("/decision"))).toBe(false);
});
