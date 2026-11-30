import { digest, fields, type OpenedReport, readLocalJson, type Totals, totals } from "./report";

export const findings = {
  missing: "Nur im Register",
  unexpected: "Nur im Paket",
  absent_both: "Erwartete Rechnung fehlt beidseitig",
  identity_mismatches: "Rechnungsnummer weicht ab",
  amount_mismatches: "Rechnungsbetrag weicht ab",
} as const;

type Counts = Record<keyof typeof findings, number>;
export type RegisterPeriod = Counts & {
  period: string;
  register_count: number;
  shadow_count: number;
  register_totals: Totals;
  shadow_totals: Totals;
};
export type RegisterSummary = {
  register_digest: string;
  complete: boolean;
  periods: RegisterPeriod[];
};

function hasFinding(row: RegisterPeriod): boolean {
  return row.missing + row.unexpected + row.absent_both + row.identity_mismatches + row.amount_mismatches > 0;
}

const count = (v: unknown): v is number =>
  typeof v === "number" && Number.isSafeInteger(v) && v >= 0 && v <= 50_000;
const totalKeys = ["net", "vat", "gross"] as const;

function period(v: unknown): v is RegisterPeriod {
  if (
    !fields(v, [
      "period",
      "register_count",
      "shadow_count",
      ...Object.keys(findings),
      "register_totals",
      "shadow_totals",
    ]) ||
    typeof v.period !== "string" ||
    !/^\d{4}-(0[1-9]|1[0-2])$/.test(v.period) ||
    !count(v.register_count) ||
    !count(v.shadow_count) ||
    !count(v.missing) ||
    !count(v.unexpected) ||
    !count(v.absent_both) ||
    !count(v.identity_mismatches) ||
    !count(v.amount_mismatches) ||
    !totals(v.register_totals) ||
    !totals(v.shadow_totals)
  )
    return false;
  const common = v.register_count - v.missing;
  if (
    common !== v.shadow_count - v.unexpected ||
    common < v.identity_mismatches ||
    common < v.amount_mismatches
  )
    return false;
  for (const key of totalKeys) {
    const register = v.register_totals[key];
    const shadow = v.shadow_totals[key];
    if (v.register_count === 0 && register !== "0.00") return false;
    if (v.shadow_count === 0 && shadow !== "0.00") return false;
    if (v.missing === 0 && v.unexpected === 0 && v.amount_mismatches === 0 && register !== shadow)
      return false;
  }
  return true;
}

export async function readRegisterControl(file: File, report: OpenedReport): Promise<RegisterSummary> {
  const { value: v } = await readLocalJson(file, 64 * 1024, "Der Registerabgleich überschreitet 64 KiB.");
  const invalid = "Erwartet wird das vollständige Abgleichergebnis von telco migration reconcile.";
  if (
    !fields(v, ["format", "snapshot_digest", "report_digest", "register_digest", "complete", "periods"]) ||
    v.format !== "telco.register-control.v1" ||
    !digest(v.snapshot_digest) ||
    !digest(v.report_digest) ||
    !digest(v.register_digest) ||
    typeof v.complete !== "boolean" ||
    !Array.isArray(v.periods) ||
    v.periods.length < 1 ||
    v.periods.length > 2 ||
    !v.periods.every(period)
  )
    throw new Error(invalid);
  if (v.snapshot_digest !== report.snapshot_digest || v.report_digest !== report.reportDigest)
    throw new Error("Der Registerabgleich gehört zu einem anderen Datenstand oder Schattenlaufbericht.");
  const months = [...new Set(report.invoices.map((i) => i.period))].sort();
  if (
    months.length !== v.periods.length ||
    v.periods.some((row, i) => row.period !== months[i]) ||
    v.complete !== v.periods.every((row) => !hasFinding(row)) ||
    v.periods.reduce((sum, row) => sum + row.register_count, 0) > 50_000
  )
    throw new Error(invalid);
  for (const row of v.periods) {
    const invoices = report.invoices.filter((i) => i.period === row.period);
    const legacy = invoices.map((i) => i.legacy).filter((value) => value !== null);
    const absent = invoices.length - legacy.length;
    if (
      legacy.length !== row.shadow_count ||
      row.absent_both > absent ||
      absent > row.absent_both + row.missing
    )
      throw new Error(invalid);
    for (const key of totalKeys) {
      const cents = legacy.reduce((sum, i) => sum + BigInt(i[key].replace(".", "")), 0n);
      if (cents !== BigInt(row.shadow_totals[key].replace(".", ""))) throw new Error(invalid);
    }
  }
  return { register_digest: v.register_digest, complete: v.complete, periods: v.periods };
}
