import { useInfiniteQuery } from "@tanstack/react-query";
import type { components } from "../api/billd.gen";
import { billd, ok } from "../api/client";
import { date } from "../lib/format";
import { Button, Loading, Problem } from "../ui/bits";
import { names } from "../ui/names";

const status = {
  matched: "Abgeglichen",
  conflicting: "Widerspruch prüfen",
  unmatched: "Referenz fehlt",
  pending_reports: "Online-Meldung ausstehend",
};
export function OnlineAbgleich({ month }: { month: string }) {
  const q = useInfiniteQuery({
    queryKey: ["online-reconciliation", month],
    initialPageParam: undefined as number | undefined,
    queryFn: ({ pageParam }) =>
      ok<components["schemas"]["OnlineReconciliation"]>(
        "billd",
        billd.GET("/online-charging/reconciliation", { params: { query: { month, after: pageParam } } }),
      ),
    getNextPageParam: (page) => page.next ?? undefined,
  });
  const totals = q.data?.pages[0];
  if (q.error) return <Problem error={q.error} />;
  if (!totals) return <Loading what="Der Abgleich" />;
  return (
    <section className="mt-3 grid gap-3 text-body" aria-label={names.reconciliation}>
      <p>
        {totals.matched} abgeglichen · {totals.conflicting} widersprüchlich · {totals.unmatched} ohne Referenz
        · {totals.pending_reports} warten auf die Online-Meldung · {totals.missing_copies} ohne
        Vermittlungskopie
      </p>
      <ol className="divide-y divide-separator">
        {q.data?.pages.flatMap((p) =>
          p.entries.map((e) => (
            <li key={e.id} className="grid gap-1 break-words py-2">
              <strong>{status[e.status]}</strong>
              <span>
                {date(e.used_on)} · {e.kind} · {e.quantity}{" "}
                {e.channel === "data" ? "Byte" : e.channel === "api" ? "Aufrufe" : "Einheiten"}
              </span>
              <span>
                Quelle {e.source} · Datensatz <code className="break-all">{e.record_key}</code>
              </span>
              {e.report && (
                <span>
                  Online-Nachweis <code className="break-all">{e.report}</code>
                </span>
              )}
            </li>
          )),
        )}
      </ol>
      {q.hasNextPage && (
        <Button isDisabled={q.isFetchingNextPage} onPress={() => void q.fetchNextPage()}>
          Weitere Vermittlungsdaten laden
        </Button>
      )}
    </section>
  );
}
