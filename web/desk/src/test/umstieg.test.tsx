import { createHash, webcrypto } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { readRegisterControl } from "../views/umstieg/register";
import { type Comparison, euros, readReport, result } from "../views/umstieg/report";
import { open, serve } from "./edge";

const totals = { net: "20.00", vat: "0.00", gross: "20.00" };
const matched = {
  key: "legacy/phone",
  item: "flat-voice",
  rate: "0",
  charge_id: "billed-voice",
  status: "matched",
  legacy: "10.00",
  calculated: "13.00",
  delta: "3.00",
  evidence: ["voice/flat"],
};
const changed = {
  account: "account-17",
  invoice: "RE-ALT-01",
  period: "2026-10",
  legacy: totals,
  calculated: totals,
  delta: "0.00",
  residual: "0.00",
  lines: [
    matched,
    { ...matched, key: "legacy/line", calculated: "7.00", delta: "-3.00", evidence: [] },
    { ...matched, key: "legacy/unchanged", legacy: "0.00", calculated: "0.00", delta: "0.00", evidence: [] },
  ],
};
const report = {
  format: "telco.shadow-report.v1",
  snapshot_digest: `sha256:${"a".repeat(64)}`,
  tariffs: { fibre: `sha256:${"b".repeat(64)}` },
  invoices: [
    changed,
    {
      ...changed,
      account: "account-18",
      invoice: null,
      legacy: null,
      delta: null,
      residual: null,
      lines: [],
    },
    { ...changed, account: "account-19", invoice: "RE-ALT-03", lines: [] },
  ],
};
const file = (body: unknown) => new File([JSON.stringify(body)], "shadow.json", { type: "application/json" });

afterEach(() => vi.unstubAllGlobals());

it("reveals offsetting line differences, filters locally and forgets the report on close", async () => {
  const requests = serve({ "/api/billd/clock": { today: "2026-11-02" } });
  const storage = vi.spyOn(Storage.prototype, "setItem");
  try {
    open("/umstieg");
    await userEvent.upload(await screen.findByLabelText(/Lokalen JSON-Bericht/), file(report));
    const row = await screen.findByRole("button", { name: /RE-ALT-01.*Abweichung.*0,00/ });
    await userEvent.click(row);
    expect(screen.getByRole("table", { name: "Summen der Rechnung in Euro" })).toBeVisible();
    expect(screen.getByText(/Tarifregeln: voice\/flat/)).toBeVisible();
    expect(screen.getAllByText(/flat-voice.*0 % USt.*billed-voice/)[0]).toBeVisible();
    expect(screen.getByText(/−3,00/)).toBeVisible();
    expect(screen.queryByText("legacy/unchanged")).toBeNull();
    await userEvent.click(screen.getByLabelText("Unveränderte einblenden"));
    expect(screen.getByText("legacy/unchanged")).toBeVisible();
    await userEvent.selectOptions(screen.getByLabelText("Ansicht"), "issues");
    expect(screen.queryByRole("button", { name: /RE-ALT-03/ })).toBeNull();
    await userEvent.type(screen.getByRole("searchbox"), "account-18");
    await userEvent.click(screen.getByRole("button", { name: /Altrechnung fehlt/ }));
    expect(screen.getByText(/Ohne Altrechnung ist kein Restbetrag berechenbar/)).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "Bericht schließen" }));
    expect(screen.queryByText("Laufergebnis")).toBeNull();
    expect(requests.every((p) => p === "/api/billd/clock")).toBe(true);
    expect(storage).not.toHaveBeenCalled();
  } finally {
    storage.mockRestore();
  }
});

it("rejects an input package and clears the preceding comparison", async () => {
  serve({});
  open("/umstieg");
  const picker = await screen.findByLabelText(/Lokalen JSON-Bericht/);
  await userEvent.upload(picker, file(report));
  await screen.findByText("Laufergebnis");
  await userEvent.upload(picker, file({ format: "telco.migration.v1", account: "sensitive-invalid-id" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Erwartet wird ein Schattenlaufbericht");
  expect(screen.queryByText(/sensitive-invalid-id|Laufergebnis/)).toBeNull();
});

it("bounds local input, checks money and distinguishes missing amounts from zero", async () => {
  const large = file(report);
  Object.defineProperty(large, "size", { value: 16 * 1024 * 1024 + 1 });
  await expect(readReport(large)).rejects.toThrow("16 MiB");
  for (const invoice of [
    { ...changed, delta: null },
    { ...changed, delta: "7.00" },
    { ...changed, residual: "0.01" },
    { ...changed, lines: [{ ...matched, delta: "0.00" }] },
    { ...changed, calculated: { ...totals, vat: "1.00" } },
    { ...changed, calculated: { ...totals, net: 0 } },
    { ...changed, lines: [{ ...matched, status: "added" }] },
  ]) {
    await expect(readReport(file({ ...report, invoices: [invoice] }))).rejects.toThrow("ungültige Felder");
  }
  await expect(readReport(file({ ...report, tariffs: { fibre: "invalid" } }))).rejects.toThrow(
    "ungültige Felder",
  );
  expect(euros("10000000000000000.25")).toBe("10.000.000.000.000.000,25 €");
});

it("reads the exact shadow report and register control published by the CLI", async () => {
  vi.stubGlobal("crypto", webcrypto);
  const body = readFileSync(resolve(process.cwd(), "../../samples/migration/report.json"), "utf8");
  const parsed = await readReport(new File([body], "report.json"));
  const control = readFileSync(resolve(process.cwd(), "../../samples/migration/control.json"), "utf8");
  const verified = await readRegisterControl(new File([control], "control.json"), parsed);
  expect(verified.complete).toBe(true);
  expect(verified.periods.map((p) => p.period)).toEqual(["2026-11", "2026-12"]);
  expect(parsed.invoices.length).toBeGreaterThan(0);
  expect(parsed.invoices.some((row) => row.lines.some((line) => line.evidence.length > 0))).toBe(true);
});

it("flags VAT-only, unexplained and unmapped differences even when the gross difference is zero", () => {
  const equal: Comparison = { ...changed, lines: [] };
  expect(result(equal)).toBe("Gleich");
  expect(result({ ...equal, legacy: { net: "19.99", vat: "0.01", gross: "20.00" } })).toBe("Abweichung");
  expect(result({ ...equal, residual: "-0.01" })).toBe("Ungeklärter Rest");
  expect(
    result({ ...equal, lines: [{ ...matched, status: "unmapped", calculated: null, charge_id: null }] }),
  ).toBe("Zuordnung fehlt");
});

const sha = (bytes: string) => `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
const controlRows = {
  period: changed.period,
  register_count: 2,
  shadow_count: 2,
  missing: 0,
  unexpected: 0,
  absent_both: 1,
  identity_mismatches: 0,
  amount_mismatches: 2,
  register_totals: { net: "40.00", vat: "0.00", gross: "40.00" },
  shadow_totals: { net: "40.00", vat: "0.00", gross: "40.00" },
};
const control = {
  format: "telco.register-control.v1",
  snapshot_digest: report.snapshot_digest,
  report_digest: sha(JSON.stringify(report)),
  register_digest: sha("legacy register"),
  complete: false,
  periods: [controlRows],
};

it("shows offsetting register discrepancies and clears a previous result on a mismatched file", async () => {
  vi.stubGlobal("crypto", webcrypto);
  const requests = serve({});
  const storage = vi.spyOn(Storage.prototype, "setItem");
  try {
    open("/umstieg");
    const picker = await screen.findByLabelText(/Lokalen JSON-Bericht/);
    await userEvent.upload(picker, file(report));
    const registerPicker = await screen.findByLabelText(/Lokales Abgleichergebnis/);
    await userEvent.upload(registerPicker, file(control));
    expect(await screen.findByRole("table", { name: "Kontrollsummen Oktober 2026" })).toBeVisible();
    expect(screen.getByText("Rechnungsbetrag weicht ab").nextElementSibling).toHaveTextContent("2");
    expect(screen.getByText("Erwartete Rechnung fehlt beidseitig").nextElementSibling).toHaveTextContent("1");
    expect(screen.getByText("Klärung erforderlich")).toBeVisible();
    await userEvent.upload(registerPicker, file({ ...control, report_digest: sha("stale") }));
    expect(await screen.findByRole("alert")).toHaveTextContent("anderen Datenstand oder Schattenlaufbericht");
    expect(screen.queryByText("Klärung erforderlich")).toBeNull();
    await userEvent.upload(registerPicker, file(control));
    await screen.findByText("Klärung erforderlich");
    await userEvent.click(screen.getByRole("button", { name: "Abgleich schließen" }));
    expect(registerPicker).toHaveFocus();
    expect(screen.queryByText("Klärung erforderlich")).toBeNull();
    await userEvent.upload(registerPicker, file(control));
    await screen.findByText("Klärung erforderlich");
    await userEvent.click(screen.getByRole("button", { name: "Bericht schließen" }));
    expect(picker).toHaveFocus();
    expect(screen.queryByText("Klärung erforderlich")).toBeNull();
    expect(requests.every((p) => p === "/api/billd/clock")).toBe(true);
    expect(storage).not.toHaveBeenCalled();
  } finally {
    storage.mockRestore();
  }
});

it("binds register controls to original bytes and refuses malformed or contradictory summaries", async () => {
  vi.stubGlobal("crypto", webcrypto);
  for (const ending of ["", "\n", "\r\n"]) {
    const parsed = await readReport(new File([JSON.stringify(report) + ending], "shadow.json"));
    expect(parsed.reportDigest).toBe(control.report_digest);
  }
  const parsed = await readReport(file(report));
  const oversized = file(control);
  Object.defineProperty(oversized, "size", { value: 65537 });
  await expect(readRegisterControl(oversized, parsed)).rejects.toThrow("64 KiB");
  for (const body of [
    { ...control, complete: true },
    { ...control, periods: [] },
    { ...control, periods: [controlRows, controlRows] },
    { ...control, periods: [{ ...controlRows, period: "2026-09" }] },
    { ...control, periods: [{ ...controlRows, shadow_count: 0 }] },
    { ...control, periods: [{ ...controlRows, amount_mismatches: 3 }] },
    { ...control, periods: [{ ...controlRows, shadow_totals: totals }] },
    { ...control, periods: [{ ...controlRows, absent_both: 0 }] },
    { ...control, format: "telco.register-findings.v1", findings: [] },
    { ...control, private_tag: "secret-sentinel" },
    { ...control, periods: [{ ...controlRows, iban: "secret-sentinel" }] },
  ]) {
    await expect(readRegisterControl(file(body), parsed)).rejects.toThrow("vollständige Abgleichergebnis");
  }
  await expect(
    readRegisterControl(file({ ...control, snapshot_digest: sha("other") }), parsed),
  ).rejects.toThrow("anderen Datenstand");
  const changedBytes = await readReport(new File([JSON.stringify(report, null, 2)], "shadow.json"));
  await expect(readRegisterControl(file(control), changedBytes)).rejects.toThrow("anderen Datenstand");
});

it("preserves exact zero invoice controls and leaves shadow review available without Web Crypto", async () => {
  vi.stubGlobal("crypto", webcrypto);
  const zero = { net: "0.00", vat: "0.00", gross: "0.00" };
  const shadow = { ...report, invoices: [{ ...changed, legacy: zero, calculated: zero, lines: [] }] };
  const parsed = await readReport(file(shadow));
  await expect(
    readRegisterControl(
      file({
        ...control,
        complete: true,
        report_digest: parsed.reportDigest,
        periods: [
          {
            ...controlRows,
            register_count: 1,
            shadow_count: 1,
            amount_mismatches: 0,
            absent_both: 0,
            register_totals: zero,
            shadow_totals: zero,
          },
        ],
      }),
      parsed,
    ),
  ).resolves.toMatchObject({ complete: true });
  vi.stubGlobal("crypto", {});
  const unbound = await readReport(file(report));
  expect(unbound.reportDigest).toBeNull();
  expect(unbound.invoices).toHaveLength(3);
});
