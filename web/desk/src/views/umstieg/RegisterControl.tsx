import { useRef, useState } from "react";
import { month } from "../../lib/format";
import { Badge, Button, Card, Status } from "../../ui/bits";
import { JsonFilePicker } from "./JsonFilePicker";
import { findings, type RegisterPeriod, type RegisterSummary, readRegisterControl } from "./register";
import { euros, type OpenedReport } from "./report";

const totals = { net: "Netto", vat: "USt.", gross: "Brutto" } as const;
const keys = <T extends object>(value: T) => Object.keys(value) as (keyof T)[];

function Period({ row }: { row: RegisterPeriod }) {
  const issues = keys(findings).filter((key) => row[key] > 0);
  return (
    <section className="min-w-0 rounded-control border border-separator p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold">{month(row.period)}</h3>
        <Badge tone={issues.length > 0 ? "critical" : "done"}>
          {issues.length > 0 ? "Klärung erforderlich" : "Übereinstimmung"}
        </Badge>
      </div>
      {issues.length > 0 && (
        <dl className="mt-3 grid gap-1 text-body">
          {issues.map((key) => (
            <div key={key} className="flex justify-between gap-2">
              <dt>{findings[key]}</dt>
              <dd className="font-semibold">{row[key]}</dd>
            </div>
          ))}
        </dl>
      )}
      <table className="mt-3 w-full table-fixed text-right text-body tabular-nums">
        <caption className="sr-only">Kontrollsummen {month(row.period)}</caption>
        <thead>
          <tr>
            <th scope="col" className="text-left">
              Merkmal
            </th>
            <th scope="col">Register</th>
            <th scope="col">Altrechnungen im Paket</th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <th scope="row" className="text-left font-normal">
              Anzahl
            </th>
            <td>{row.register_count}</td>
            <td>{row.shadow_count}</td>
          </tr>
          {keys(totals).map((key) => (
            <tr key={key}>
              <th scope="row" className="text-left font-normal">
                {totals[key]}
              </th>
              <td className="break-all">{euros(row.register_totals[key])}</td>
              <td className="break-all">{euros(row.shadow_totals[key])}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

export function RegisterControl({ report }: { report: OpenedReport }) {
  const [control, setControl] = useState<RegisterSummary>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const sequence = useRef(0);
  const picker = useRef<HTMLInputElement>(null);
  async function load(file: File) {
    const request = ++sequence.current;
    setError("");
    setControl(undefined);
    setLoading(true);
    try {
      const parsed = await readRegisterControl(file, report);
      if (request === sequence.current) setControl(parsed);
    } catch (e) {
      if (request === sequence.current)
        setError(e instanceof Error ? e.message : "Registerabgleich konnte nicht geöffnet werden.");
    } finally {
      if (request === sequence.current) setLoading(false);
    }
  }
  return (
    <Card
      title="Abgleich mit dem Rechnungsregister"
      aside={
        control && (
          <Button
            onPress={() => {
              setControl(undefined);
              picker.current?.focus();
            }}
          >
            Abgleich schließen
          </Button>
        )
      }
    >
      {report.reportDigest ? (
        <>
          <JsonFilePicker
            picker={picker}
            label={control ? "Anderes Abgleichergebnis öffnen" : "Lokales Abgleichergebnis (JSON) öffnen"}
            onFile={load}
          />
          {!control && (
            <p className="mt-2 text-body text-text-2">
              Wählen Sie die Ausgabe von <code>telco migration reconcile</code> für diesen Schattenlauf.
            </p>
          )}
        </>
      ) : (
        <p className="text-body">
          Öffnen Sie den Desk über HTTPS oder auf localhost, um die Prüfsumme des Schattenlaufs zu
          vergleichen.
        </p>
      )}
      {loading && <p role="status">Registerabgleich wird gelesen …</p>}
      {error && (
        <Status tone="critical" role="alert">
          {error}
        </Status>
      )}
      {control && (
        <>
          <p role="status" className="my-3 text-body">
            {control.complete ? (
              "Laut Abgleich stimmen alle Altrechnungen mit dem Register überein."
            ) : (
              <>
                Ermitteln Sie die betroffenen Rechnungen lokal mit{" "}
                <code className="break-words">
                  telco migration reconcile package.json register.json --details
                </code>{" "}
                und prüfen Sie sie im Quellsystem.
              </>
            )}
          </p>
          <div className="grid gap-3 lg:grid-cols-2">
            {control.periods.map((row) => (
              <Period key={row.period} row={row} />
            ))}
          </div>
          <details className="mt-3 text-body">
            <summary className="cursor-pointer text-accent">Prüfsumme des Registers</summary>
            <p className="mt-1 break-all num text-callout">{control.register_digest}</p>
          </details>
        </>
      )}
    </Card>
  );
}
