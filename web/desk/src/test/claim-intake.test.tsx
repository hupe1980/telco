import assert from "node:assert/strict";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { components } from "../api/contractd.gen";
import { open } from "./edge";

type Intake = components["schemas"]["OutageIntake"];
type Receipt = components["schemas"]["OutageClaimReceipt"];
const id = "01a1f9e3-0000-7000-8000-000000000001";
const other = "01a1f9e3-0000-7000-8000-000000000002";
const path = "/api/contractd/outage-cases";
const first = {
  id: other,
  channel: "portal",
  received_on: "2026-03-01",
  received_at: "2026-03-01T10:00:00Z",
};
const item = {
  id,
  account: "konto",
  subscription: "anschluss",
  state: "reported",
  revision: 1,
  reported_on: "2026-03-01",
  claims: [],
  claim: null,
};

function edge(put: (key: string, body: Intake) => Promise<Response> | Response) {
  let claimed = false;
  const calls: { key: string; body: Intake }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (request: Request) => {
      const url = new URL(request.url).pathname;
      if (request.method === "PUT" && url.startsWith(`${path}/${id}/claims/`)) {
        const key = url.slice(url.lastIndexOf("/") + 1);
        const body: Intake = await request.json();
        calls.push({ key, body });
        const reply = await put(key, body);
        if (reply.ok) claimed = true;
        return reply;
      }
      if (url === `${path}/${id}`)
        return Response.json(claimed ? { ...item, claim: first, claims: [first], state: "received" } : item);
      if (url === `${path}/${other}`) return Response.json({ ...item, id: other });
      if (url === path) return Response.json({ cases: [{ ...item, id: other }], next: null });
      return Response.json({}, { status: 404 });
    }),
  );
  open(`/stoerungen/${id}`);
  return calls;
}

function receipt(key: string, body: Intake, changes?: Partial<Receipt>) {
  return Response.json({
    ...item,
    claim: {
      id: key,
      channel: body.channel,
      received_on: "2026-10-25",
      received_at: body.received_at,
      ...changes,
    },
  });
}

function time(value: string) {
  fireEvent.change(screen.getByLabelText(/Ursprünglicher Eingang/), { target: { value } });
}

async function prepare(value = "2026-10-27T11:04:23") {
  await screen.findByLabelText("Eingangsreferenz");
  time(value);
  await userEvent.type(screen.getByLabelText("Eingangsreferenz"), "Akte-17");
}

function submit() {
  return userEvent.click(screen.getByRole("button", { name: "Antrag erfassen" }));
}

afterEach(() => vi.unstubAllGlobals());

it("blocks a skipped Berlin hour, requires the original occurrence, and keeps its receipt across case refresh", async () => {
  const calls = edge(receipt);
  await prepare("2026-03-29T02:15");
  expect(screen.getByRole("alert")).toHaveTextContent("Diese Ortszeit gibt es in Berlin nicht");
  expect(screen.getByRole("button", { name: "Antrag erfassen" })).toBeDisabled();
  time("2026-10-25T02:30");
  await userEvent.click(screen.getByRole("radio", { name: /Erste Uhrzeit \(UTC\+02:00\)/ }));
  time("2026-10-25T02:31:16");
  expect(screen.getByRole("radio", { name: /Erste Uhrzeit/ })).not.toBeChecked();
  expect(screen.getByRole("button", { name: "Antrag erfassen" })).toBeDisabled();
  expect(calls).toHaveLength(0);

  await userEvent.click(screen.getByRole("radio", { name: /Zweite Uhrzeit \(UTC\+01:00\)/ }));
  await submit();
  const status = (await screen.findByText("Antrag erfasst.")).closest('[role="status"]');
  assert(status && calls[0]);
  expect(status).toHaveFocus();
  expect(calls).toHaveLength(1);
  expect(calls[0]?.body).toEqual({
    channel: "phone",
    received_at: "2026-10-25T01:31:16.000Z",
    reference: "Akte-17",
  });
  expect(status).toHaveTextContent(calls[0].key);
  expect(status.querySelector("time")).toHaveAttribute("datetime", calls[0].body.received_at);
  expect(await screen.findByText(new RegExp(`Beleg ${first.id}`))).toBeVisible();

  const refresh = screen.getByRole("button", { name: "Stand aktualisieren" });
  await userEvent.click(refresh);
  expect(refresh).toHaveFocus();
  expect(status).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Weiteren Antrag nachtragen" }));
  expect(screen.getByLabelText("Eingangsweg")).toHaveFocus();
  expect(screen.getByLabelText("Eingangsreferenz")).toHaveValue("");
  await prepare();
  await submit();
  await screen.findByText("Antrag erfasst.");
  expect(calls[1]?.key).toBeTruthy();
  expect(calls[1]?.key).not.toEqual(calls[0]?.key);
});

it("reuses the exact command across an uncertain response and a mismatched acknowledgement", async () => {
  let attempts = 0;
  const calls = edge((key, body) => {
    attempts++;
    if (attempts === 1) throw new Error("connection closed");
    if (attempts === 2) return receipt(key, body, { received_at: "2026-10-27T11:04:23Z" });
    return receipt(key, body);
  });
  await prepare();
  await submit();
  expect(await screen.findByText(/Eingang unbestätigt/)).toBeVisible();
  assert(calls[0]);
  expect(screen.getByText(calls[0].key)).toBeVisible();
  expect(screen.getByLabelText("Eingangsreferenz")).toBeDisabled();
  await userEvent.click(screen.getByRole("button", { name: "Denselben Antrag erneut senden" }));
  expect(await screen.findByText("Der Eingangsbeleg konnte nicht bestätigt werden.")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Denselben Antrag erneut senden" }));
  expect(await screen.findByText("Antrag erfasst.")).toBeVisible();
  expect(calls).toEqual([calls[0], calls[0], calls[0]]);
});

it("permits correcting a rejected first intake and distinguishes key conflicts from uncertain delivery", async () => {
  let attempts = 0;
  const calls = edge(() =>
    ++attempts === 1
      ? Response.json({ code: "outage.invalid", detail: "Zeitangabe prüfen." }, { status: 422 })
      : Response.json({ code: "outage.conflict", detail: "Fallangaben weichen ab." }, { status: 409 }),
  );
  await prepare();
  await submit();
  expect(await screen.findByText("Zeitangabe prüfen.")).toBeVisible();
  expect(screen.getByLabelText("Eingangsreferenz")).toBeEnabled();
  time("2026-10-25T03:04");
  expect(screen.queryByRole("alert")).toBeNull();
  await submit();
  expect(await screen.findByText(/Zu dieser Nummer liegen andere Angaben vor/)).toBeVisible();
  assert(calls[1]);
  expect(screen.getByText(calls[1].key)).toBeVisible();
  expect(calls[1].body.received_at).toBe("2026-10-25T02:04:00.000Z");
  expect(screen.queryByText(/Eingang unbestätigt/)).toBeNull();
  expect(screen.queryByRole("button", { name: /erneut senden/ })).toBeNull();
});

it("shows the pending key for recovery and keeps a late reply out of another case", async () => {
  let finish!: (reply: Response) => void;
  const delayed = new Promise<Response>((resolve) => {
    finish = resolve;
  });
  const calls = edge(() => delayed);
  await prepare();
  await submit();
  await waitFor(() => expect(calls).toHaveLength(1));
  assert(calls[0]);
  expect(screen.getByText(calls[0].key)).toBeVisible();
  await userEvent.click(screen.getByRole("link", { name: "Zur Fallliste" }));
  await userEvent.click(await screen.findByRole("link", { name: /Ausfall vom/ }));
  await screen.findByLabelText("Eingangsreferenz");
  const { key, body } = calls[0];
  await act(async () => finish(receipt(key, body)));
  expect(screen.getByLabelText("Eingangsreferenz")).toHaveValue("");
  expect(screen.queryByText(calls[0].key)).toBeNull();
  expect(screen.queryByText("Antrag erfasst.")).toBeNull();
});

it("validates the original reference in UTF-8 bytes before submission", async () => {
  const calls = edge(receipt);
  await prepare();
  const input = screen.getByLabelText("Eingangsreferenz");
  const user = userEvent.setup();
  await user.clear(input);
  await user.click(input);
  const longReference = "A".repeat(161);
  await user.paste(longReference);
  expect(input).toHaveValue(longReference);
  expect(input).toHaveAttribute("aria-invalid", "true");
  for (const invalid of ["   ", "Ä".repeat(81), "A\u0007B"]) {
    fireEvent.change(input, { target: { value: invalid } });
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByRole("alert")).toBeVisible();
    expect(screen.getByRole("button", { name: "Antrag erfassen" })).toBeDisabled();
  }
  expect(calls).toHaveLength(0);
  fireEvent.change(input, { target: { value: "Ä".repeat(80) } });
  await submit();
  await screen.findByText("Antrag erfasst.");
  expect(calls[0]?.body.reference).toBe("Ä".repeat(80));
});
