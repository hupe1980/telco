import { useInfiniteQuery } from "@tanstack/react-query";
import { Link, useNavigate, useParams, useSearch } from "@tanstack/react-router";
import type { components } from "../api/billd.gen";
import { billd, ok } from "../api/client";
import { date } from "../lib/format";
import { Card, Empty, Loading, Page, Problem } from "../ui/bits";

type UsagePage = components["schemas"]["UsagePage"];
const route = "/anschluesse/$subscription/nutzung";

export function Anschlussnutzung() {
  const { subscription } = useParams({ from: route });
  const { monat } = useSearch({ from: route });
  const navigate = useNavigate({ from: route });
  const result = useInfiniteQuery({
    queryKey: ["anschlussnutzung", subscription, monat],
    initialPageParam: { period: monat, after: undefined } as { period?: string; after?: string },
    queryFn: ({ pageParam }) =>
      ok<UsagePage>(
        "billd",
        billd.GET("/subscriptions/{id}/usage", {
          params: { path: { id: subscription }, query: pageParam },
        }),
      ),
    getNextPageParam: (last) => (last.next === null ? undefined : { period: last.period, after: last.next }),
  });
  const records = result.data?.pages.flatMap((page) => page.records) ?? [];
  return (
    <Page title="Anschlussnutzung" lead={<span className="break-all">Anschluss {subscription}</span>}>
      <Card title="Verbrauchsnachweise">
        <label className="my-3 flex flex-wrap items-center gap-3">
          Nutzungsmonat
          <input
            className="rounded-control border border-control-edge bg-surface-raised px-2 py-1"
            type="month"
            value={monat ?? result.data?.pages[0]?.period ?? ""}
            onChange={(e) => void navigate({ search: { monat: e.target.value || undefined } })}
          />
        </label>
        {result.isPending && <Loading what="Die Verbrauchsnachweise" />}
        {result.isError && <Problem error={result.error} />}
        {result.isSuccess && !records.length && <Empty>Für diesen Monat liegt keine Nutzung vor.</Empty>}
        {records.length > 0 && (
          <div className="overflow-x-auto">
            <table className="w-full text-left text-body">
              <caption className="sr-only">Nutzung nach Quellkennung</caption>
              <thead>
                <tr>
                  {["Nutzungstag", "Quelle und Tarifmerkmal", "Basiseinheiten", "Eingang", "Abrechnung"].map(
                    (h) => (
                      <th key={h} scope="col" className="p-2">
                        {h}
                      </th>
                    ),
                  )}
                </tr>
              </thead>
              <tbody>
                {records.map((r) => (
                  <tr key={r.id} className="border-t border-separator">
                    <td className="p-2">{date(r.used_on)}</td>
                    <td className="p-2">
                      {r.kind}
                      <span className="block break-all num text-callout text-text-2">{r.id}</span>
                    </td>
                    <td className="p-2 tabular-nums">{BigInt(r.quantity).toLocaleString("de-DE")}</td>
                    <td className="p-2">{date(r.received_on)}</td>
                    <td className="p-2">
                      {r.bill_id ? (
                        <Link
                          className="text-accent underline"
                          to="/abrechnungen/$bill"
                          params={{ bill: r.bill_id }}
                        >
                          Abrechnung öffnen
                        </Link>
                      ) : r.online_report ? (
                        "Online bewertet"
                      ) : r.prepaid_revision ? (
                        "Prepaid bewertet"
                      ) : (
                        "Offen"
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {result.hasNextPage && (
          <button
            type="button"
            className="mt-3 rounded-control border border-control-edge bg-surface-raised px-3.5 py-1.5 text-headline hover:bg-fill"
            disabled={result.isFetchingNextPage}
            onClick={() => void result.fetchNextPage()}
          >
            {result.isFetchingNextPage ? "Wird geladen …" : "Weitere Nachweise laden"}
          </button>
        )}
      </Card>
    </Page>
  );
}
