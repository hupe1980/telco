import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { visit } from "./appointments";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());

it("keeps responsibility separate from approval and reads the credit back from accounting", async () => {
  const path = `/api/contractd/appointment-cases/${visit.id}`;
  const proposed = {
    ...visit,
    state: "proposed",
    amount: "12.00",
    rule: "DE-TKG-58-4-appointment",
    decision: {
      provider_responsible: true,
      reason: "Der Einsatzleiter bestätigt das Versäumnis.",
      actor: "desk",
    },
  };
  const approved = { ...proposed, state: "approved", approved_on: "2026-11-05", approved_by: "desk" };
  const seen = serve({
    [path]: visit,
    [`${path}/decision`]: proposed,
    [`${path}/approval`]: approved,
    [`/api/accountingd/appointment-credits/${visit.id}`]: {
      id: visit.id,
      subscription: visit.subscription,
      account: visit.account,
      amount: "12.00",
      approved_on: approved.approved_on,
      rule: approved.rule,
      reference: "ENT-007",
    },
  });
  open(`/terminfaelle/${visit.id}`);
  await screen.findByText("Verantwortung strittig");
  expect(screen.queryByRole("button", { name: /Gutschrift.*freigeben/ })).toBeNull();
  await userEvent.selectOptions(screen.getByLabelText("Ergebnis der Prüfung"), "provider");
  await userEvent.type(screen.getByLabelText("Begründung der Entscheidung"), proposed.decision.reason);
  await userEvent.click(screen.getByRole("button", { name: "Entscheidung festhalten" }));
  expect(await screen.findByText(/20 % von 60,00.*mindestens 10,00/)).toBeVisible();
  await userEvent.click(await screen.findByRole("button", { name: /Gutschrift über 12,00.*freigeben/ }));
  expect(await screen.findByText("ENT-007")).toBeVisible();
  expect(screen.getByText(/12,00.*gutgeschrieben/)).toBeVisible();
  expect(screen.queryByRole("button", { name: /Gutschrift.*freigeben/ })).toBeNull();
  expect(seen.filter((s) => s.endsWith("/approval"))).toHaveLength(1);
});

it("opens a case for the selected subscription and records a manual agreement", async () => {
  const path = "/api/contractd/appointment-cases";
  const item = { ...visit, state: "awaiting-evidence", evidence: [] };
  const requests: { path: string; body: unknown }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      const p = new URL(req.url).pathname;
      if (req.method === "POST") requests.push({ path: p, body: await req.json() });
      const body = p.endsWith("/evidence")
        ? { ...item, evidence: [visit.evidence[0]] }
        : p === path && req.method === "GET"
          ? []
          : p.startsWith(path)
            ? item
            : {};
      return Response.json(body);
    }),
  );
  open(`/terminfaelle/neu?anschluss=${visit.subscription}`);
  expect(await screen.findByLabelText("Anschluss-ID")).toHaveValue(visit.subscription);
  await userEvent.clear(screen.getByLabelText("Besuchs-ID"));
  await userEvent.type(screen.getByLabelText("Besuchs-ID"), visit.id);
  await userEvent.type(screen.getByLabelText("Vertraglicher Monatspreis (€)"), "60,00");
  await userEvent.type(screen.getByLabelText("Tarifnachweis"), visit.tariff_reference);
  await userEvent.click(screen.getByRole("button", { name: "Fall eröffnen" }));
  const day = await screen.findByLabelText("Besuchstag");
  await userEvent.type(day, "2026-11-04");
  await userEvent.click(screen.getByRole("button", { name: "Nachweis speichern" }));
  expect(await screen.findByText("Nachweis gespeichert.")).toBeVisible();
  expect(requests).toEqual([
    {
      path,
      body: {
        id: visit.id,
        subscription: visit.subscription,
        monthly_fee: "60.00",
        tariff_reference: visit.tariff_reference,
      },
    },
    {
      path: `${path}/${visit.id}/evidence`,
      body: {
        specversion: "1.0",
        type: "de.telco.desk.appointment",
        id: expect.any(String),
        source: "urn:telco:desk",
        subject: visit.id,
        dataschema: "urn:open-utility-stack:appointment:1",
        data: {
          profile: "appointment@1",
          client_reference: visit.id,
          status: "confirmed",
          on: { date: "2026-11-04", zone: "Europe/Berlin" },
        },
      },
    },
  ]);
});

it("reuses the evidence ID after a lost acknowledgement", async () => {
  const path = `/api/contractd/appointment-cases/${visit.id}`;
  const submitted: Record<string, unknown>[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (request: Request) => {
      const p = new URL(request.url).pathname;
      if (p === `${path}/evidence`) {
        submitted.push(await request.json());
        if (submitted.length === 1) throw new TypeError("connection closed");
      }
      return Response.json(p.startsWith(path) ? visit : {});
    }),
  );
  open(`/terminfaelle/${visit.id}`);
  await userEvent.type(await screen.findByLabelText("Besuchstag"), "2026-11-04");
  const save = screen.getByRole("button", { name: "Nachweis speichern" });
  await userEvent.click(save);
  expect(await screen.findByRole("alert")).toHaveTextContent("contractd antwortet nicht.");
  await userEvent.click(save);
  await screen.findByText("Nachweis gespeichert.");
  expect(submitted).toHaveLength(2);
  expect(submitted[1]).toEqual(submitted[0]);
});

it("shows an approved credit as pending until accounting confirms posting", async () => {
  serve({
    [`/api/contractd/appointment-cases/${visit.id}`]: {
      ...visit,
      state: "approved",
      amount: "12.00",
      approved_by: "desk",
      approved_on: "2026-11-05",
    },
  });
  open(`/terminfaelle/${visit.id}`);
  expect(await screen.findByRole("status")).toHaveTextContent("Die Buchung im Journal steht aus.");
  expect(screen.queryByText(/gutgeschrieben/)).toBeNull();
});

it("requires the reviewer to identify a documented visit day before resolving conflicting reports", async () => {
  const path = `/api/contractd/appointment-cases/${visit.id}`;
  const otherDay = "2026-11-05";
  const row = {
    ...visit,
    decision_dates: ["2026-11-04", otherDay],
    evidence: [
      ...visit.evidence,
      {
        source: "urn:fieldlink:nord",
        id: "slot-2",
        type: "de.fieldlink.visit.confirmed",
        kind: "agreed" as const,
        actor: "fieldlink",
        recorded_on: otherDay,
        data: { on: otherDay },
      },
      {
        source: "urn:fieldlink:nord",
        id: "visit-2",
        type: "de.fieldlink.visit.failed",
        kind: "failed" as const,
        actor: "fieldlink",
        recorded_on: otherDay,
        data: { on: otherDay, reason: "Sturm", responsible: "nobody" },
      },
    ],
  };
  const decisions: unknown[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      const p = new URL(req.url).pathname;
      if (p === `${path}/decision`) {
        const body = await req.json();
        decisions.push(body);
        return Response.json({
          ...row,
          state: "proposed",
          amount: "12.00",
          rule: "DE-TKG-58-4-appointment",
          decision: { ...body, actor: "desk", decided_on: otherDay },
        });
      }
      return Response.json(p === path ? row : {});
    }),
  );
  open(`/terminfaelle/${visit.id}`);
  await userEvent.selectOptions(await screen.findByLabelText("Ergebnis der Prüfung"), "other");
  expect(screen.queryByLabelText("Belegter Besuchstag")).toBeNull();
  expect(
    screen.getByText(/Der Bericht nennt weder den Anbieter noch den Kunden als Verursacher/),
  ).toBeVisible();
  await userEvent.selectOptions(screen.getByLabelText("Ergebnis der Prüfung"), "provider");
  const day = screen.getByLabelText("Belegter Besuchstag");
  expect(day).toHaveValue("");
  await userEvent.type(
    screen.getByLabelText("Begründung der Entscheidung"),
    "Vereinbarung und Besuchsbericht geprüft.",
  );
  await userEvent.click(screen.getByRole("button", { name: "Entscheidung festhalten" }));
  expect(decisions).toHaveLength(0);
  await userEvent.selectOptions(day, otherDay);
  await userEvent.click(screen.getByRole("button", { name: "Entscheidung festhalten" }));
  expect(await screen.findByText("Besuchstag: 05.11.2026")).toBeVisible();
  expect(decisions).toEqual([
    { incident_on: otherDay, provider_responsible: true, reason: "Vereinbarung und Besuchsbericht geprüft." },
  ]);
});

it("records a failed visit in the shared profile and shows where each report came from", async () => {
  const path = `/api/contractd/appointment-cases/${visit.id}`;
  const sent: Record<string, unknown>[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      const p = new URL(req.url).pathname;
      if (p === `${path}/evidence`) sent.push(await req.json());
      return Response.json(p.startsWith(path) ? visit : {});
    }),
  );
  open(`/terminfaelle/${visit.id}`);
  expect(await screen.findByText("Glasbau Nord GmbH")).toBeVisible();
  expect(screen.getAllByText("de.fieldlink.visit.failed")).toHaveLength(1);
  expect(screen.getAllByText("visit-1")).toHaveLength(3);
  await userEvent.selectOptions(screen.getByLabelText("Meldung"), "failed");
  await userEvent.type(screen.getByLabelText("Besuchstag"), "2026-11-04");
  await userEvent.type(screen.getByLabelText("Ausführende Firma (optional)"), "Glasbau Nord GmbH");
  await userEvent.selectOptions(screen.getByLabelText("Gemeldete Verantwortung"), "firm");
  await userEvent.click(screen.getByLabelText("Verantwortung ist strittig"));
  await userEvent.click(screen.getByRole("button", { name: "Nachweis speichern" }));
  await screen.findByText("Nachweis gespeichert.");
  expect(sent[0]?.data).toEqual({
    profile: "appointment@1",
    client_reference: visit.id,
    status: "failed",
    on: { date: "2026-11-04", zone: "Europe/Berlin" },
    performer: "Glasbau Nord GmbH",
    disputed: true,
    responsible: "firm",
  });
});

it("records a call-off with who called it off and shows it on the case", async () => {
  const path = `/api/contractd/appointment-cases/${visit.id}`;
  const row = {
    ...visit,
    state: "proposed",
    amount: "12.00",
    rule: "DE-TKG-58-4-appointment",
    evidence: [
      visit.evidence[0],
      {
        id: "visit-1/off",
        type: "de.fieldlink.visit.cancelled",
        kind: "called-off" as const,
        source: "urn:fieldlink:nord",
        actor: "fieldlink",
        recorded_on: "2026-11-04",
        data: { on: "2026-11-04", by: "firm", cancelled_at: "2026-11-04T06:15:00Z" },
      },
    ],
  };
  const sent: Record<string, unknown>[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      const p = new URL(req.url).pathname;
      if (p === `${path}/evidence`) sent.push(await req.json());
      return Response.json(p.startsWith(path) ? row : {});
    }),
  );
  open(`/terminfaelle/${visit.id}`);
  expect(await screen.findByText("Termin abgesagt · 04.11.2026")).toBeVisible();
  expect(screen.getByText(/Abgesagt durch Ausführende Firma am/)).toHaveTextContent(
    "Abgesagt durch Ausführende Firma am 04.11.2026, 07:15 Uhr",
  );
  await userEvent.selectOptions(screen.getByLabelText("Meldung"), "called-off");
  await userEvent.type(screen.getByLabelText("Tag der Absage"), "2026-11-04");
  await userEvent.selectOptions(screen.getByLabelText("Abgesagt durch"), "client");
  await userEvent.type(screen.getByLabelText("Zeitpunkt der Absage (optional)"), "2026-11-04T07:15");
  await userEvent.click(screen.getByRole("button", { name: "Nachweis speichern" }));
  await screen.findByText("Nachweis gespeichert.");
  expect(sent[0]?.data).toEqual({
    profile: "appointment@1",
    client_reference: visit.id,
    status: "cancelled",
    on: { date: "2026-11-04", zone: "Europe/Berlin" },
    cancelled_by: "client",
    cancelled_at: "2026-11-04T06:15:00.000Z",
  });
});
