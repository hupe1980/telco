import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { components } from "../api/agentd.gen";
import { ApiError, agentd, ok } from "../api/client";
import { eur } from "../lib/format";
import { Button, Card, Problem } from "../ui/bits";

type Investigation = components["schemas"]["Investigation"];
const reason: Record<string, string> = {
  product: "Eine Tarifversion ist für den Vergleich nicht freigegeben.",
  first: "Es fehlt eine Rechnung für den direkten Vormonat.",
  cancelled: "Eine der beiden Rechnungen wurde storniert.",
  basis: "Die Rechnungen verwenden unterschiedliche Preisgrundlagen.",
  retention: "Ein Prüfnachweis ist abgelaufen.",
  size: "Der Vergleich umfasst mehr als 32 geänderte Tarifpositionen.",
  totals: "Die Rechnungspositionen und die versiegelten Summen stimmen nicht überein.",
  unverified: "Es liegt kein bestätigter Befund vor.",
};

function ComparisonTotals({ evidence }: { evidence: components["schemas"]["Evidence"] }) {
  const totals = evidence.reconciliation;
  const rows = [
    ["Vormonat brutto", eur(totals.previous_gross)],
    [evidence.prices === "net" ? "Positionen netto" : "Positionen brutto", eur(totals.position_delta, true)],
    ...(totals.additional_vat_delta === null
      ? []
      : [["Umsatzsteuer", eur(totals.additional_vat_delta, true)]]),
  ];
  return (
    <table className="w-full table-fixed text-sm tabular-nums [overflow-wrap:anywhere]">
      <caption className="pb-2 text-left font-semibold">
        Bruttodifferenz {eur(evidence.gross_delta, true)}
      </caption>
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

export function BillInvestigation({ id }: { id: string }) {
  const client = useQueryClient();
  const key = ["bill-investigation", id];
  const path = "/investigations/{bill}";
  const params = { path: { bill: id } };
  const query = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => ok<Investigation>("agentd", agentd.GET(path, { params, signal })),
    retry: false,
    gcTime: 0,
    refetchInterval: (q) => (q.state.data?.status === "running" ? 2000 : false),
  });
  const action = useMutation({
    mutationFn: (method: "PUT" | "DELETE") =>
      ok<Investigation>(
        "agentd",
        method === "PUT" ? agentd.PUT(path, { params }) : agentd.DELETE(path, { params }),
      ),
    onSuccess: (data) => client.setQueryData(key, data),
  });
  if (query.error instanceof ApiError && query.error.status === 404 && query.error.code === "404")
    return null;
  if (!query.data && !query.error) return null;
  const data = query.error ? undefined : query.data;
  const evidence = data?.evidence;
  const chosen = data?.finding && evidence?.changes[data.finding.index];
  return (
    <Card title="KI-Rechnungsvergleich">
      <div className="grid gap-3 text-sm">
        {evidence && <ComparisonTotals evidence={evidence} />}
        <div aria-live="polite">
          {query.error ? (
            <Problem error={query.error} />
          ) : (
            <>
              {data?.status === "ready" && (
                <p>Die KI-Assistenz prüft geänderte Tarifpositionen anhand der versiegelten Rechnungen.</p>
              )}
              {data?.status === "running" && <p>KI-Prüfung läuft. Sie können die Rechnung schließen.</p>}
              {data?.status === "cancelled" && <p>Untersuchung beendet.</p>}
              {data?.status === "failed" && (
                <p>Die KI-Prüfung ist fehlgeschlagen. Bitte prüfen Sie die Belege.</p>
              )}
              {data?.status === "tax-only" && (
                <p>
                  Die Nettopositionen sind gleich geblieben. Die Bruttodifferenz entspricht der Änderung der
                  Umsatzsteuer.
                </p>
              )}
              {data?.status === "unchanged" && <p>Die Summen je Tarifposition sind gleich geblieben.</p>}
              {data?.status === "handoff" && (
                <p>Manuelle Prüfung erforderlich. {reason[data.reason ?? ""]}</p>
              )}
              {data?.status === "completed" && chosen && (
                <>
                  <p className="font-semibold">{chosen.label}</p>
                  <p>
                    {data.finding?.claim === "last_discount_month"
                      ? "Im Vormonat ist für diesen entfallenen Rabatt der letzte Rabattmonat belegt."
                      : "Der Betrag hat sich geändert. Die Ursache ist offen."}
                  </p>
                </>
              )}
            </>
          )}
        </div>
        {data?.status === "ready" && (
          <Button isDisabled={action.isPending} onPress={() => action.mutate("PUT")}>
            Abweichung untersuchen
          </Button>
        )}
        {data?.status === "running" && (
          <Button isDisabled={action.isPending} onPress={() => action.mutate("DELETE")}>
            Untersuchung stoppen
          </Button>
        )}
        {action.error && <Problem error={action.error} />}
        {evidence && !query.error && (
          <details>
            <summary className="cursor-pointer font-medium">Rechnungen und Prüffälle</summary>
            <p className="my-2">
              <Link className="underline" to="/rechnungen/$bill" params={{ bill: evidence.previous }}>
                {evidence.previous_number}
              </Link>{" "}
              bis {evidence.number}
            </p>
            <p className="mb-2 flex flex-wrap gap-x-3">
              <a className="underline" href={`/api/billd/bill-replays/${evidence.previous}`} download>
                Prüffall Vormonat
              </a>
              <a className="underline" href={`/api/billd/bill-replays/${evidence.current}`} download>
                Prüffall aktuell
              </a>
            </p>
            <ul className="space-y-2">
              {evidence.changes.map((row, i) => (
                <li key={`${row.old_lines}/${row.new_lines}`}>
                  <strong>
                    {i + 1}. {row.label} · {eur(row.delta, true)}
                  </strong>
                  <br />
                  {eur(row.before)} → {eur(row.after)} ({evidence.prices === "net" ? "netto" : "brutto"})
                  <br />
                  <small>
                    Prüfzeilen im Vormonat: {row.old_lines.join(", ") || "—"} · aktuell:{" "}
                    {row.new_lines.join(", ") || "—"}
                  </small>
                </li>
              ))}
            </ul>
          </details>
        )}
      </div>
    </Card>
  );
}
