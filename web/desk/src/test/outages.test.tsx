import { act, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { open, serve } from "./edge";

const id = "01a1f9e3-0000-7000-8000-000000000001";
const path = `/api/contractd/outage-cases/${id}`;
const claim = { id: "receipt-17", received_on: "2026-11-05", channel: "phone" };
const item = {
  id,
  subscription: "glasfaser-1",
  account: "konto-1",
  state: "proposed",
  revision: 4,
  approved_cents: null,
  assessment_cents: 2000,
  monthly_fee_cents: 6000,
  reported_on: "2026-11-02",
  repaired_on: "2026-11-08",
  claim,
  claims: [claim],
  owner: "Service Nord",
  reason: "Minderung bestätigt.",
  breakdown: { gross_cents: 2400, reduction_applied_cents: 400, first_band_days: 2, later_band_days: 1 },
  observations: [],
};
afterEach(() => vi.unstubAllGlobals());

it("opens an actionable queue item and requires the displayed revision for the named operator's approval", async () => {
  const seen = serve({ "/api/contractd/outage-cases": { cases: [item], next: null }, [path]: item });
  open("/stoerungen");
  await userEvent.click(await screen.findByRole("link", { name: /Ausfall vom.*Service Nord/ }));
  await screen.findByText(/24,00.*vor Minderung.*4,00.*angerechnet/);
  const reads: unknown[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      if (req.method === "POST") reads.push(await req.json());
      return Response.json({
        ...item,
        state: "pending",
        approved_by: "support-a",
        approved_on: "2026-11-09",
        approved_cents: 2000,
      });
    }),
  );
  await userEvent.click(screen.getByRole("button", { name: /Gutschrift über 20,00.*freigeben/ }));
  expect(await screen.findByText("Das Kontosystem hat die Gutschrift noch nicht angenommen.")).toBeVisible();
  expect(reads).toEqual([{ expected_revision: 4 }]);
  expect(seen).toContain(path);
  expect(screen.queryByRole("button", { name: /Gutschrift über/ })).toBeNull();
});

it("keeps unverified findings unknown and reports a revision conflict without approving", async () => {
  serve({ [path]: { ...item, state: "review", assessment_cents: null } });
  open(`/stoerungen/${id}`);
  const loss = await screen.findByLabelText("Durchgehender vollständiger Ausfall");
  expect(loss).toHaveValue("unknown");
  await userEvent.type(screen.getByLabelText("Störungsnachweis"), "Beleg-17");
  await userEvent.type(screen.getByLabelText("Begründung und offene Nachweise"), "Ersatzgerät prüfen");
  await userEvent.type(screen.getByLabelText("Zuständige Stelle"), "Netzbetrieb");
  await userEvent.click(screen.getByText("Bereits geleistete Entschädigung belegen"));
  const complete = screen.getByLabelText("Der belegte Ausgleich deckt den gesamten Anspruch.");
  expect(complete).not.toBeChecked();
  await userEvent.selectOptions(screen.getByLabelText("Frühere Entschädigung für diese Störung"), "yes");
  await userEvent.type(screen.getByLabelText("Abrechnungsbeleg"), "Beleg-2026");
  await userEvent.type(screen.getByLabelText("Bereits gezahlt (€)"), "20");
  await userEvent.click(complete);
  const requests: unknown[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      requests.push({ path: new URL(req.url).pathname, body: await req.json() });
      return Response.json(
        { code: "outage.conflict", detail: "Fall zwischenzeitlich geändert." },
        { status: 409 },
      );
    }),
  );
  await userEvent.click(screen.getByRole("button", { name: "Prüfung speichern" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Fall zwischenzeitlich geändert.");
  expect(requests).toMatchObject([
    {
      path: `${path}/reviews/4`,
      body: {
        monthly_fee_cents: null,
        total_loss: "unknown",
        settlement_consent: "unknown",
        settlement_complete: true,
        settlement_cents: 2000,
        settlement_reference: "Beleg-2026",
        owner: "Netzbetrieb",
      },
    },
  ]);
  expect(screen.queryByRole("button", { name: /Gutschrift über/ })).toBeNull();
});

const reference = "00000000-abcd-4000-8000-000000000017";
const lookup = `/api/contractd/outage-claims/${reference}`;
const located = {
  case_id: id,
  claim: { id: reference, channel: "portal", received_on: "2026-11-05", received_at: "2026-11-05T10:03:00Z" },
};

it("opens the owning case from an exact receipt outside the loaded queue", async () => {
  const seen = serve({
    "/api/contractd/outage-cases": { cases: [], next: null },
    [lookup]: located,
    [path]: item,
  });
  open("/stoerungen");
  const input = await screen.findByRole("textbox", { name: "Eingangsbeleg" });
  await userEvent.type(input, "unvollständig{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent("vollständige Belegnummer");
  expect(seen).not.toContain(lookup);
  await userEvent.clear(input);
  await userEvent.type(input, `  ${reference.toUpperCase()}  {Enter}`);
  const link = await screen.findByRole("link", { name: "Zugehörigen Störungsfall öffnen" });
  expect(seen.filter((url) => url === lookup)).toHaveLength(1);
  expect(link).toHaveAttribute("href", `/stoerungen/${id}`);
  expect(screen.getByText(reference)).toBeVisible();
  expect(screen.getByText("Antrag gefunden.")).toHaveAttribute("role", "status");
  expect(screen.getByText("Kundenportal", { exact: false })).toHaveTextContent("11:03");
  expect(seen).not.toContain(path);
  await userEvent.click(link);
  expect(await screen.findByText(/24,00.*vor Minderung/)).toBeVisible();
});

it("retries a missing receipt and clears the visible result when the search changes", async () => {
  let searches = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      if (new URL(req.url).pathname === lookup) {
        if (searches++ === 0) return Response.json({ code: "not-found" }, { status: 404 });
        return Response.json(located);
      }
      return Response.json({ cases: [], next: null });
    }),
  );
  open("/stoerungen");
  const input = await screen.findByRole("textbox", { name: "Eingangsbeleg" });
  await userEvent.type(input, `${reference}{Enter}`);
  expect(await screen.findByText(/kein Antrag gefunden/)).toHaveAttribute("role", "status");
  await userEvent.click(screen.getByRole("button", { name: "Antrag suchen" }));
  expect(await screen.findByRole("link", { name: "Zugehörigen Störungsfall öffnen" })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Suche leeren" }));
  expect(input).toHaveValue("");
  expect(input).toHaveFocus();
  expect(screen.queryByText(reference)).toBeNull();
  expect(screen.queryByRole("link", { name: "Zugehörigen Störungsfall öffnen" })).toBeNull();
});

it("keeps a late lookup from repopulating a cleared search", async () => {
  let resolve!: (response: Response) => void;
  const promise = new Promise<Response>((done) => {
    resolve = done;
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) =>
      new URL(req.url).pathname === lookup ? promise : Response.json({ cases: [], next: null }),
    ),
  );
  open("/stoerungen");
  const input = await screen.findByRole("textbox", { name: "Eingangsbeleg" });
  await userEvent.type(input, `${reference}{Enter}`);
  expect(await screen.findByText(/Eingangsbeleg wird gesucht/)).toHaveAttribute("role", "status");
  await userEvent.click(screen.getByRole("button", { name: "Suche leeren" }));
  await act(async () => resolve(Response.json(located)));
  expect(input).toHaveFocus();
  expect(screen.queryByText(reference)).toBeNull();
  expect(screen.queryByRole("link", { name: "Zugehörigen Störungsfall öffnen" })).toBeNull();
});
