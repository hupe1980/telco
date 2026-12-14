import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { paths } from "../api/billd.gen";
import { ApiError, billd, ok } from "../api/client";
import { eur } from "../lib/format";
import { Badge, Card, Problem } from "../ui/bits";

type Comparison = paths["/bills/{id}/comparison"]["get"]["responses"]["200"]["content"]["application/json"];

const refusal: Record<string, string> = {
  first: "Es gibt keine Rechnung für den direkten Vormonat.",
  cancelled: "Eine der beiden Rechnungen wurde storniert.",
  basis: "Die Rechnungen verwenden unterschiedliche Preisgrundlagen.",
  retention: "Ein Prüffall ist nicht mehr aufbewahrt.",
  size: "Mehr als 32 Tarifpositionen haben sich geändert.",
  totals: "Die Positionen und die versiegelten Summen stimmen nicht überein.",
};

function Totals({ c }: { c: Comparison }) {
  const totals = c.reconciliation;
  if (!totals || c.gross_delta == null) return null;
  const rows = [
    ["Vormonat brutto", eur(totals.previous_gross)],
    [c.prices === "net" ? "Positionen netto" : "Positionen brutto", eur(totals.position_delta, true)],
    ...(totals.additional_vat_delta == null
      ? []
      : [["Umsatzsteuer", eur(totals.additional_vat_delta, true)]]),
  ];
  return (
    <table className="w-full table-fixed text-sm tabular-nums [overflow-wrap:anywhere]">
      <caption className="pb-2 text-left font-semibold">Bruttodifferenz {eur(c.gross_delta, true)}</caption>
      <tbody>
        {rows.map(([label, amount]) => (
          <tr key={label}>
            <th scope="row" className="py-0.5 text-left font-normal">
              {label}
            </th>
            <td className="text-right">{amount}</td>
          </tr>
        ))}
      </tbody>
      <tfoot>
        <tr className="border-t border-line">
          <th scope="row" className="pt-1 text-left">
            Aktuell brutto
          </th>
          <td className="pt-1 text-right font-semibold">{eur(totals.current_gross)}</td>
        </tr>
      </tfoot>
    </table>
  );
}

/** What changed against the previous month, and why — decided by rules, never by a model. */
export function BillComparison({ id }: { id: string }) {
  const query = useQuery({
    queryKey: ["bill-comparison", id],
    queryFn: ({ signal }) =>
      ok<Comparison>("billd", billd.GET("/bills/{id}/comparison", { params: { path: { id } }, signal })),
  });
  if (query.error instanceof ApiError && query.error.status === 404) return null;
  const c = query.data;
  return (
    <Card title="Änderung zum Vormonat">
      <div className="grid gap-3 text-sm" aria-live="polite">
        {query.error ? (
          <Problem error={query.error} />
        ) : !c ? null : c.refusal ? (
          <p>Kein Vergleich: {refusal[c.refusal] ?? c.refusal}</p>
        ) : (
          <>
            <Totals c={c} />
            {c.changes.length === 0 ? (
              <p>
                {c.gross_delta === "0.00" || Number(c.gross_delta) === 0
                  ? "Die Summen je Tarifposition sind gleich geblieben."
                  : "Die Positionen sind gleich geblieben; die Differenz ist die Umsatzsteuer."}
              </p>
            ) : (
              <ul className="space-y-3">
                {c.changes.map((row) => (
                  <li key={`${row.old_lines}/${row.new_lines}`}>
                    <p className="font-medium">
                      {row.label} · {eur(row.delta, true)}
                    </p>
                    <p className="text-muted">
                      {eur(row.before)} → {eur(row.after)} ({c.prices === "net" ? "netto" : "brutto"})
                    </p>
                    <p className="mt-1">
                      <Badge tone={row.cause === "open" ? "warn" : "ok"}>
                        {row.cause === "open" ? "Ursache offen" : "belegt"}
                      </Badge>{" "}
                      {row.why}
                    </p>
                  </li>
                ))}
              </ul>
            )}
            {c.previous && (
              <p className="text-muted">
                Verglichen mit{" "}
                <Link className="underline" to="/rechnungen/$bill" params={{ bill: c.previous }}>
                  {c.previous_number}
                </Link>
              </p>
            )}
          </>
        )}
      </div>
    </Card>
  );
}
