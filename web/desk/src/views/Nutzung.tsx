import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { ok, usaged } from "../api/client";
import type { components } from "../api/usaged.gen";
import { date } from "../lib/format";
import { Card, Empty, Loading, Page, Problem } from "../ui/bits";

type Receipt = components["schemas"]["VoiceReceipt"];
type Summary = components["schemas"]["VoiceSummary"];
const statuses = {
  accepted: "Übernommen",
  duplicate: "Duplikate",
  reconciliation: "Online-Abgleich",
  held: "Zu klären",
  rejected: "Abgelehnt",
  suppressed: "Ohne Berechnung",
} as const;

function Batch({ batch }: { batch: Summary }) {
  const [expanded, setExpanded] = useState(false);
  const result = useQuery({
    queryKey: ["voice-batch", batch.id],
    enabled: expanded,
    queryFn: () =>
      ok<Receipt>("usaged", usaged.GET("/voice-batches/{id}", { params: { path: { id: batch.id } } })),
  });
  return (
    <Card title={batch.source}>
      <p className="text-body text-text-2">
        {date(batch.received_on)} · Nummernplan {batch.plan}
      </p>
      <p className="break-all num text-callout text-text-2">Import {batch.id}</p>
      <dl className="my-3 flex flex-wrap gap-4">
        {Object.entries(statuses).map(([key, label]) =>
          batch.counts[key] ? (
            <div key={key}>
              <dt className="text-body">{label}</dt>
              <dd className="num">{batch.counts[key]}</dd>
            </div>
          ) : null,
        )}
      </dl>
      <button
        type="button"
        className="rounded-control border border-control-edge bg-surface-raised px-3.5 py-1.5 text-headline hover:bg-fill"
        aria-expanded={expanded}
        onClick={() => setExpanded(!expanded)}
      >
        {expanded ? "Zeilen ausblenden" : "Importzeilen anzeigen"}
      </button>
      {expanded &&
        (result.isPending ? (
          <Loading what="Die Importzeilen" />
        ) : result.isError ? (
          <Problem error={result.error} />
        ) : (
          <ol className="my-3 space-y-1">
            {result.data.rows.map((r) => (
              <li key={r.row}>
                Zeile {r.row} · {r.reason}
              </li>
            ))}
          </ol>
        ))}
    </Card>
  );
}
export function Nutzung() {
  const result = useQuery({
    queryKey: ["voice-batches"],
    queryFn: () => ok<Summary[]>("usaged", usaged.GET("/voice-batches")),
  });
  return (
    <Page title="Gesprächsimporte" lead="Die letzten 50 Importe aus der Vermittlung.">
      {result.isPending ? (
        <Loading what="Die Importe" />
      ) : result.isError ? (
        <Problem error={result.error} />
      ) : result.data.length ? (
        result.data.map((batch) => <Batch key={batch.id} batch={batch} />)
      ) : (
        <Empty>Es wurden noch keine Gesprächsdaten importiert.</Empty>
      )}
    </Page>
  );
}
