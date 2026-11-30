import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { open } from "./edge";

afterEach(() => vi.unstubAllGlobals());

it("finds a previous day's held units and refreshes the queue after reprocessing", async () => {
  let released = false;
  const queries: string[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      const url = new URL(req.url);
      if (url.pathname.endsWith("/retry")) released = true;
      if (url.pathname === "/api/billd/mobile-holds") queries.push(url.search);
      const data = url.pathname.endsWith("/retry")
        ? { status: "accepted", reason: "accepted" }
        : url.pathname.endsWith("/clock")
          ? { today: "2026-11-07" }
          : {
              cohort: null,
              received_records: 1,
              held_records: released ? 0 : 1,
              oldest_held_on: released ? null : "2026-11-05",
              held_quantities: { bytes: released ? "0" : "9007199254740993", seconds: "0", messages: "0" },
              holds: released
                ? []
                : [
                    {
                      id: "00000000-0000-4000-8000-000000000001",
                      source: "switch-east",
                      used_on: "2026-11-05",
                      unit: "bytes",
                      quantity: "9007199254740993",
                      reason: "unmapped-group",
                      rating_group: 102,
                    },
                  ],
              next: null,
            };
      return Response.json(data);
    }),
  );
  open("/mobilfunk");
  expect(await screen.findByText("Ratinggruppe nicht zugeordnet")).toBeVisible();
  expect(screen.getByText("9.007.199.254.740.993")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Erneut prüfen" }));
  await screen.findByText("Nutzung übernommen.");
  expect(await screen.findByText("Keine offenen Zuordnungen für diese Auswahl.")).toBeVisible();
  expect(queries).toContain("?scope=open");
});

it("saves a dated source mapping and requires a receipt for a permanent disposition", async () => {
  const id = "00000000-0000-4000-8000-000000000001";
  const evidence = "a7454ea1-e8e9-4758-ae53-f6fce80d7c55";
  const writes: { path: string; body: unknown }[] = [];
  const user = userEvent.setup();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (req: Request) => {
      const url = new URL(req.url);
      if (req.method === "PUT") {
        writes.push({ path: url.pathname, body: await req.json() });
        return Response.json({ id });
      }
      return Response.json(
        url.pathname.endsWith("/clock")
          ? { today: "2026-11-07" }
          : {
              cohort: null,
              received_records: 1,
              held_records: 1,
              oldest_held_on: "2026-11-05",
              held_quantities: { bytes: "1", seconds: "0", messages: "0" },
              holds: [
                {
                  id,
                  source: "west",
                  rating_group: 42,
                  used_on: "2026-11-05",
                  reason: "unmapped-group",
                  quantity: "1",
                  unit: "bytes",
                },
              ],
              next: null,
            },
      );
    }),
  );
  open("/mobilfunk");
  await user.click(await screen.findByText("Tarifzuordnung anlegen"));
  await user.type(screen.getByLabelText("Nutzungsart im Preisbuch"), "data");
  await user.click(screen.getByRole("button", { name: "Zuordnung speichern" }));
  await screen.findByText("Zuordnung gespeichert. Der Datensatz kann erneut geprüft werden.");
  expect(writes[0]?.body).toEqual({
    source: "west",
    rating_group: 42,
    unit: "bytes",
    kind: "data",
    from: "2026-11-05",
  });
  await user.click(screen.getByText("Beleggestützt ausschließen"));
  const submit = screen.getByRole("button", { name: "Mit Beleg ausschließen" });
  expect(submit).toBeDisabled();
  expect(screen.queryByRole("option", { name: "Extern abgerechnet und belegt" })).toBeNull();
  await user.selectOptions(screen.getByLabelText("Bestätigter Sachverhalt"), "confirmed-duplicate");
  await user.type(screen.getByLabelText("Belegkennung (UUID)"), evidence);
  await user.click(submit);
  await screen.findByText("Datensatz mit Beleg ausgeschlossen.");
  expect(writes[1]).toEqual({
    path: `/api/billd/mobile-holds/${id}/disposition`,
    body: { outcome: "confirmed-duplicate", evidence },
  });
});
