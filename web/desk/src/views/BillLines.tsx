import { useQuery } from "@tanstack/react-query";
import type { components } from "../api/billd.gen";
import { billd, ok } from "../api/client";
import { date, eur } from "../lib/format";
import { Badge, Card, Loading, Problem } from "../ui/bits";
import { ReplyDraft } from "./ReplyDraft";

type Explanation = components["schemas"]["Explanation"];
type Briefing = components["schemas"]["Briefing"];
type Cite = components["schemas"]["Cite"];

const missing: Record<string, string> = {
  record: "Der Prüffall zu dieser Rechnung ist nicht mehr aufbewahrt.",
  book: "Das Preisbuch, mit dem versiegelt wurde, ist nicht geladen",
  fingerprint: "Das geladene Preisbuch weicht vom versiegelten Stand ab",
  recomputation: "Die Nachberechnung ergibt nicht diese Zeile.",
  "contract-date": "Kein Vertragsdatum erklärt den anteiligen Zeitraum.",
};

const event: Record<string, string> = {
  start: "Vertragsbeginn",
  end: "Vertragsende",
  "plan-change": "Tarifwechsel",
};

/** One piece of evidence as a short, hoverable chip. */
function Evidence({ cite }: { cite: Cite }) {
  const [label, detail] =
    cite.type === "rule"
      ? [`Tarif ${cite.book}`, `${cite.rule} · ${cite.fingerprint}`]
      : cite.type === "contract"
        ? [`${event[cite.event] ?? cite.event} ${date(cite.date)}`, `Anschluss ${cite.subscription}`]
        : cite.type === "usage"
          ? [
              cite.records.length === 1 ? "1 Nutzungsdatensatz" : `${cite.records.length} Nutzungsdatensätze`,
              cite.records.join(", "),
            ]
          : [`Berechnet für ${cite.month}`, cite.charges.join(", ")];
  return (
    <li title={detail} className="rounded-full border border-line bg-raise px-2 py-0.5 text-xs text-muted">
      {label}
    </li>
  );
}

function Verdict({ line }: { line: Briefing }) {
  if (line.verdict.status === "confirmed") return <Badge tone="ok">nachgerechnet</Badge>;
  return <Badge tone="warn">nicht bestätigt</Badge>;
}

function Line({ bill, line }: { bill: string; line: Briefing }) {
  const confirmed = line.verdict.status === "confirmed";
  const reason = "missing" in line.verdict ? line.verdict.missing : undefined;
  return (
    <li className="border-t border-line first:border-t-0">
      <details className="group">
        <summary className="grid cursor-pointer grid-cols-[1.5rem_1fr_auto] items-baseline gap-x-3 gap-y-1 py-2 text-sm hover:bg-soft sm:grid-cols-[1.5rem_1fr_auto_auto]">
          <span className="text-right tabular-nums text-muted">{line.line}</span>
          <span className="min-w-0 [overflow-wrap:anywhere]">
            {line.label}
            <span className="ml-2 text-muted">
              {date(line.from)}
              {line.to !== line.from && `–${date(line.to)}`}
            </span>
          </span>
          <span className="text-right font-medium tabular-nums">{eur(line.amount)}</span>
          <span className="col-start-2 sm:col-start-auto">
            <Verdict line={line} /> <span className="text-accent group-open:hidden">Warum?</span>
          </span>
        </summary>
        <div className="grid gap-3 pb-4 pl-9 text-sm">
          {confirmed ? (
            <ol className="grid gap-2">
              {line.claims.map((claim) => (
                <li key={`${claim.kind}:${claim.text}`}>
                  <p>{claim.text}</p>
                  <ul className="mt-1 flex flex-wrap gap-1" aria-label="Belege">
                    {claim.cites.map((cite) => (
                      <Evidence key={JSON.stringify(cite)} cite={cite} />
                    ))}
                  </ul>
                </li>
              ))}
            </ol>
          ) : (
            <p className="text-warn">
              Nicht bestätigt: {missing[reason?.reason ?? ""] ?? "Unbekannter Grund."}
              {reason?.reference ? ` (${reason.reference})` : ""} Die Zeile wird nicht erklärt, statt zu
              raten.
            </p>
          )}
          {confirmed && <ReplyDraft bill={bill} line={line.line} />}
        </div>
      </details>
    </li>
  );
}

/** Every line of the bill with the rules' answer to „Warum?“, each claim with its evidence. */
export function BillLines({ id }: { id: string }) {
  const query = useQuery({
    queryKey: ["bill-explanation", id],
    queryFn: ({ signal }) =>
      ok<Explanation>("billd", billd.GET("/bills/{id}/explanation", { params: { path: { id } }, signal })),
  });
  const confirmed = query.data?.lines.filter((l) => l.verdict.status === "confirmed").length ?? 0;
  return (
    <Card
      title="Positionen"
      aside={query.data && `${confirmed} von ${query.data.lines.length} nachgerechnet`}
    >
      {query.isError ? (
        <Problem error={query.error} />
      ) : !query.data ? (
        <Loading what="Die Begründung" />
      ) : (
        <ol aria-label="Rechnungspositionen">
          {query.data.lines.map((line) => (
            <Line key={line.line} bill={id} line={line} />
          ))}
        </ol>
      )}
    </Card>
  );
}
