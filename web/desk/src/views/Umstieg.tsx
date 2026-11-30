import { useMemo, useRef, useState } from "react";
import { month } from "../lib/format";
import { Badge, Button, Card, Empty, Page } from "../ui/bits";
import { JsonFilePicker } from "./umstieg/JsonFilePicker";
import { RegisterControl } from "./umstieg/RegisterControl";
import {
  type Comparison,
  euros,
  lineChanged,
  type OpenedReport,
  readReport,
  result,
  type Totals,
} from "./umstieg/report";

const categories = { matched: "Zugeordnet", added: "Neu", removed: "Entfallen", unmapped: "Ohne Zuordnung" };
const amounts: [keyof Totals, string][] = [
  ["net", "Netto"],
  ["vat", "USt."],
  ["gross", "Brutto"],
];
const pageSize = 25;
const field = "min-w-0 rounded-lg border border-line bg-raise px-3 py-2 text-sm";

function InvoiceDetails({ row }: { row: Comparison }) {
  const [all, setAll] = useState(false);
  const [limit, setLimit] = useState(pageSize);
  const changed = row.lines.filter(lineChanged);
  const lines = all ? row.lines : changed;
  return (
    <div className="grid gap-4 border-t border-line p-4">
      <table className="w-full text-right text-sm">
        <caption className="sr-only">Summen der Rechnung in Euro</caption>
        <thead>
          <tr className="text-muted">
            <th scope="col" className="text-left">
              Betrag
            </th>
            <th scope="col">Altsystem</th>
            <th scope="col">telco</th>
          </tr>
        </thead>
        <tbody>
          {amounts.map(([key, label]) => (
            <tr key={key}>
              <th scope="row" className="text-left font-normal">
                {label}
              </th>
              <td>{row.legacy ? euros(row.legacy[key]) : "Fehlt"}</td>
              <td>{euros(row.calculated[key])}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="text-sm">
        {row.residual === null ? (
          "Ohne Altrechnung ist kein Restbetrag berechenbar."
        ) : (
          <>
            Ungeklärter Rest: <strong>{euros(row.residual)}</strong>
          </>
        )}
      </p>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold">Positionen</h3>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={all}
            onChange={(e) => {
              setAll(e.target.checked);
              setLimit(pageSize);
            }}
          />
          Unveränderte einblenden
        </label>
      </div>
      {lines.length ? (
        <ul className="divide-y divide-line">
          {lines.slice(0, limit).map((l) => (
            <li className="grid gap-2 py-3 text-sm" key={l.key}>
              <div className="flex flex-wrap items-baseline justify-between gap-2">
                <strong className="break-all">{l.key}</strong>
                <Badge tone={l.status === "unmapped" ? "warn" : "muted"}>{categories[l.status]}</Badge>
              </div>
              <p className="break-all text-xs text-muted">
                {l.item ?? "Tarifposition unbekannt"} · {l.rate.replace(".", ",")} % USt.
                {l.charge_id && <> · Entgelt-ID: {l.charge_id}</>}
              </p>
              <dl className="grid grid-cols-3 gap-2">
                <div>
                  <dt className="text-muted">Alt</dt>
                  <dd>{l.legacy === null ? "—" : euros(l.legacy)}</dd>
                </div>
                <div>
                  <dt className="text-muted">telco</dt>
                  <dd>{l.calculated === null ? "—" : euros(l.calculated)}</dd>
                </div>
                <div>
                  <dt className="text-muted">Differenz</dt>
                  <dd>{euros(l.delta)}</dd>
                </div>
              </dl>
              {!!l.evidence.length && (
                <p className="break-all text-xs text-muted">Tarifregeln: {l.evidence.join(", ")}</p>
              )}
            </li>
          ))}
        </ul>
      ) : (
        <p className="text-sm text-muted">
          {all ? "Keine Positionen im Bericht." : "Es gibt keine geänderten Positionen."}
        </p>
      )}
      {lines.length > limit && (
        <div>
          <Button onPress={() => setLimit((v) => v + pageSize)}>Weitere Positionen anzeigen</Button>
        </div>
      )}
    </div>
  );
}

function ReportView({ report, clear }: { report: OpenedReport; clear: () => void }) {
  const [filter, setFilter] = useState("all");
  const [search, setSearch] = useState("");
  const [limit, setLimit] = useState(pageSize);
  const [selected, setSelected] = useState<Comparison | null>(null);
  const entries = useMemo(() => report.invoices.map((row) => ({ row, status: result(row) })), [report]);
  const changed = entries.filter((e) => e.status !== "Gleich").length;
  const needle = search.trim().toLocaleLowerCase("de");
  const visible = entries.filter(
    ({ row, status }) =>
      (filter === "all" || status !== "Gleich") &&
      [row.account, row.invoice ?? "", row.period].some((v) => v.toLocaleLowerCase("de").includes(needle)),
  );
  return (
    <>
      <Card title="Laufergebnis" aside={<Button onPress={clear}>Bericht schließen</Button>}>
        <dl className="flex flex-wrap gap-x-10 gap-y-2">
          <div>
            <dt className="text-sm text-muted">Rechnungsvergleiche</dt>
            <dd className="text-2xl font-semibold">{entries.length}</dd>
          </div>
          <div>
            <dt className="text-sm text-muted">Zu prüfen</dt>
            <dd className="text-2xl font-semibold">{changed}</dd>
          </div>
        </dl>
        <details className="mt-4 text-sm">
          <summary className="cursor-pointer text-accent">Datenstand und Tarifversionen</summary>
          <dl className="mt-2 grid gap-2">
            <div>
              <dt>Datenstand (SHA-256)</dt>
              <dd className="break-all font-mono text-xs">{report.snapshot_digest}</dd>
            </div>
            {Object.entries(report.tariffs).map(([ref, hash]) => (
              <div key={ref}>
                <dt className="break-all">{ref}</dt>
                <dd className="break-all font-mono text-xs">{hash}</dd>
              </div>
            ))}
          </dl>
        </details>
      </Card>
      <RegisterControl report={report} />
      <Card title="Rechnungsvergleich">
        <div className="mb-4 grid gap-3 sm:grid-cols-[1fr_auto]">
          <label className="grid gap-1 text-sm">
            Konto, Rechnung oder Monat
            <input
              type="search"
              className={field}
              value={search}
              onChange={(e) => {
                setSearch(e.target.value);
                setLimit(pageSize);
              }}
            />
          </label>
          <label className="grid gap-1 text-sm">
            Ansicht
            <select
              className={field}
              value={filter}
              onChange={(e) => {
                setFilter(e.target.value);
                setLimit(pageSize);
              }}
            >
              <option value="all">Alle Rechnungen</option>
              <option value="issues">Nur zu prüfen</option>
            </select>
          </label>
        </div>
        {visible.length === 0 ? (
          <Empty>
            {entries.length ? "Keine Rechnungen für diese Auswahl." : "Der Bericht enthält keine Rechnungen."}
          </Empty>
        ) : (
          <ul className="grid gap-2">
            {visible.slice(0, limit).map(({ row, status }) => (
              <li key={`${row.account}:${row.period}`} className="min-w-0 rounded-xl border border-line">
                <button
                  className="flex w-full flex-wrap items-center justify-between gap-3 p-3 text-left hover:bg-soft"
                  type="button"
                  aria-expanded={selected === row}
                  onClick={() => setSelected(selected === row ? null : row)}
                >
                  <span className="grid gap-1">
                    <strong className="break-all">
                      {row.invoice ?? "Altrechnung fehlt"} · {month(row.period)}
                    </strong>
                    <span className="break-all text-sm text-muted">Konto {row.account}</span>
                  </span>
                  <span className="grid justify-items-start gap-1 sm:justify-items-end">
                    <Badge tone={status === "Gleich" ? "ok" : "warn"}>{status}</Badge>
                    {row.delta !== null && <span className="text-sm">Differenz {euros(row.delta)}</span>}
                  </span>
                </button>
                {selected === row && <InvoiceDetails row={row} />}
              </li>
            ))}
          </ul>
        )}
        {visible.length > limit && (
          <div className="mt-3">
            <Button onPress={() => setLimit((v) => v + pageSize)}>Weitere Rechnungen anzeigen</Button>
          </div>
        )}
      </Card>
    </>
  );
}

export function Umstieg() {
  const [report, setReport] = useState<OpenedReport>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const sequence = useRef(0);
  const picker = useRef<HTMLInputElement>(null);
  async function load(file: File) {
    const request = ++sequence.current;
    setReport(undefined);
    setError("");
    setLoading(true);
    try {
      const parsed = await readReport(file);
      if (sequence.current === request) setReport(parsed);
    } catch (e) {
      if (sequence.current === request)
        setError(e instanceof Error ? e.message : "Der Bericht konnte nicht geöffnet werden.");
    } finally {
      if (sequence.current === request) setLoading(false);
    }
  }
  return (
    <Page title="Umstieg" lead="Rechnungen aus dem Altsystem mit der telco-Abrechnung vergleichen.">
      <Card title="Schattenlaufbericht öffnen">
        <JsonFilePicker
          picker={picker}
          label={report ? "Anderen Schattenlaufbericht öffnen" : "Lokalen JSON-Bericht öffnen (bis 16 MiB)"}
          onFile={load}
        />
        <p className="mt-2 text-sm text-muted">
          Der Bericht bleibt im Arbeitsspeicher dieses Tabs. Erzeugen Sie ihn mit{" "}
          <code>telco migration shadow</code>. Prüfen Sie ihn gegen die Quelldatei mit{" "}
          <code>telco migration verify</code>.
        </p>
        {loading && <p role="status">Bericht wird gelesen …</p>}
        {error && (
          <p role="alert" className="mt-2 text-sm font-semibold text-warn">
            {error}
          </p>
        )}
      </Card>
      {report && (
        <ReportView
          key={report.reportDigest ?? report.snapshot_digest}
          report={report}
          clear={() => {
            sequence.current++;
            setReport(undefined);
            picker.current?.focus();
          }}
        />
      )}
    </Page>
  );
}
