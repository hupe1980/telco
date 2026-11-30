export type Totals = { net: string; vat: string; gross: string };
export type Line = {
  key: string;
  item: string | null;
  rate: string;
  charge_id: string | null;
  status: "matched" | "added" | "removed" | "unmapped";
  legacy: string | null;
  calculated: string | null;
  delta: string;
  evidence: string[];
};
export type Comparison = {
  account: string;
  period: string;
  invoice: string | null;
  legacy: Totals | null;
  calculated: Totals;
  delta: string | null;
  residual: string | null;
  lines: Line[];
};
export type ShadowReport = {
  format: "telco.shadow-report.v1";
  snapshot_digest: string;
  tariffs: Record<string, string>;
  invoices: Comparison[];
};

const MAX_BYTES = 16 * 1024 * 1024;
const amount = (v: unknown): v is string => typeof v === "string" && /^-?\d{1,29}\.\d{2}$/.test(v);
const text = (v: unknown): v is string => typeof v === "string" && v.length > 0;
export const digest = (v: unknown): v is string => typeof v === "string" && /^sha256:[0-9a-f]{64}$/.test(v);
const cents = (v: string) => BigInt(v.replace(".", ""));
const nullableAmount = (v: unknown) => v === null || amount(v);
const object = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === "object" && !Array.isArray(v);
export function fields(v: unknown, keys: string[]): v is Record<string, unknown> {
  return object(v) && Object.keys(v).length === keys.length && keys.every((k) => Object.hasOwn(v, k));
}

export function totals(v: unknown): v is Totals {
  return (
    fields(v, ["net", "vat", "gross"]) &&
    amount(v.net) &&
    amount(v.vat) &&
    amount(v.gross) &&
    cents(v.net) + cents(v.vat) === cents(v.gross)
  );
}

function line(v: unknown): v is Line {
  if (
    !fields(v, ["key", "item", "rate", "charge_id", "status", "legacy", "calculated", "delta", "evidence"]) ||
    !text(v.key) ||
    !(v.item === null || text(v.item)) ||
    !(v.charge_id === null || text(v.charge_id)) ||
    !text(v.rate) ||
    !/^\d{1,3}(?:\.\d{1,28})?$/.test(v.rate) ||
    Number(v.rate) > 100 ||
    !amount(v.delta) ||
    !Array.isArray(v.evidence) ||
    !v.evidence.every(text)
  )
    return false;
  if (!nullableAmount(v.legacy) || !nullableAmount(v.calculated)) return false;
  const difference =
    (typeof v.calculated === "string" ? cents(v.calculated) : 0n) -
    (typeof v.legacy === "string" ? cents(v.legacy) : 0n);
  if (difference !== cents(v.delta)) return false;
  switch (v.status) {
    case "matched":
      return amount(v.legacy) && amount(v.calculated);
    case "added":
      return v.legacy === null && amount(v.calculated);
    case "removed":
    case "unmapped":
      return amount(v.legacy) && v.calculated === null;
    default:
      return false;
  }
}

function comparison(v: unknown): v is Comparison {
  if (
    !fields(v, ["account", "period", "invoice", "legacy", "calculated", "delta", "residual", "lines"]) ||
    !text(v.account) ||
    !text(v.period) ||
    !/^\d{4}-(0[1-9]|1[0-2])$/.test(v.period) ||
    !totals(v.calculated) ||
    !nullableAmount(v.delta) ||
    !nullableAmount(v.residual) ||
    !Array.isArray(v.lines) ||
    !v.lines.every(line)
  )
    return false;
  if (new Set(v.lines.map((l) => l.key)).size !== v.lines.length) return false;
  if (v.legacy === null) {
    return (
      v.invoice === null &&
      v.delta === null &&
      v.residual === null &&
      v.lines.every((l) => l.status === "added")
    );
  }
  if (!totals(v.legacy) || !text(v.invoice) || !amount(v.delta) || !amount(v.residual)) return false;
  const delta = cents(v.calculated.gross) - cents(v.legacy.gross);
  const explained = v.lines.reduce((sum, l) => sum + cents(l.delta), 0n);
  return cents(v.delta) === delta && cents(v.residual) === delta - explained;
}

export async function readLocalJson(file: File, maxBytes: number, tooLarge: string) {
  if (file.size > maxBytes) throw new Error(tooLarge);
  try {
    const bytes = new Uint8Array(await file.arrayBuffer());
    const value: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    return { bytes, value };
  } catch {
    throw new Error("Die Datei enthält keinen lesbaren UTF-8-JSON-Bericht.");
  }
}

/** The CLI hashes the emitted JSON before appending stdout's LF or CRLF. */
async function reportDigest(bytes: Uint8Array<ArrayBuffer>): Promise<string | null> {
  if (!globalThis.crypto?.subtle) return null;
  let end = bytes.length;
  if (end > 0 && bytes[end - 1] === 10) {
    end--;
    if (end > 0 && bytes[end - 1] === 13) end--;
  }
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes.subarray(0, end)));
  return `sha256:${Array.from(hash, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

export type OpenedReport = ShadowReport & { reportDigest: string | null };

export async function readReport(file: File): Promise<OpenedReport> {
  const { bytes, value: v } = await readLocalJson(file, MAX_BYTES, "Der Bericht überschreitet 16 MiB.");
  if (!object(v) || v.format !== "telco.shadow-report.v1")
    throw new Error("Erwartet wird ein Schattenlaufbericht im Format telco.shadow-report.v1.");
  if (
    !fields(v, ["format", "snapshot_digest", "tariffs", "invoices"]) ||
    !digest(v.snapshot_digest) ||
    !object(v.tariffs) ||
    !Object.entries(v.tariffs).every(([key, hash]) => text(key) && digest(hash)) ||
    !Array.isArray(v.invoices) ||
    !v.invoices.every(comparison) ||
    new Set(v.invoices.map((i) => `${i.account}:${i.period}`)).size !== v.invoices.length
  ) {
    throw new Error("Der Schattenlaufbericht ist unvollständig oder enthält ungültige Felder.");
  }
  return {
    format: "telco.shadow-report.v1",
    snapshot_digest: v.snapshot_digest,
    tariffs: v.tariffs as Record<string, string>,
    invoices: v.invoices,
    reportDigest: await reportDigest(bytes),
  };
}

const integer = new Intl.NumberFormat("de-DE", { useGrouping: true });
/** Keep every cent from the CLI, including amounts above the browser's safe integer range. */
export function euros(v: string): string {
  const [whole, cents] = v.replace(/^-/, "").split(".");
  return `${v.startsWith("-") ? "−" : ""}${integer.format(BigInt(whole ?? "0"))},${cents} €`;
}
const nonzero = (v: string | null) => v !== null && cents(v) !== 0n;

export function lineChanged(row: Line) {
  return row.status !== "matched" || nonzero(row.delta);
}

export function result(row: Comparison) {
  if (!row.legacy) return "Altrechnung fehlt";
  if (nonzero(row.residual)) return "Ungeklärter Rest";
  if (row.lines.some((l) => l.status === "unmapped")) return "Zuordnung fehlt";
  if (
    nonzero(row.delta) ||
    cents(row.legacy.net) !== cents(row.calculated.net) ||
    cents(row.legacy.vat) !== cents(row.calculated.vat) ||
    row.lines.some(lineChanged)
  )
    return "Abweichung";
  return "Gleich";
}
