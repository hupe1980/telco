import { useInfiniteQuery } from "@tanstack/react-query";
import { contractd, ok } from "../api/client";
import type { components } from "../api/contractd.gen";
import { date } from "../lib/format";
import { Card, Empty, Loading, Page, Problem } from "../ui/bits";

type Order = components["schemas"]["CarrierOrder"];

function milestone(order: Order) {
  if (order.cancelled_on) return "Storniert";
  if (order.completed_on) return "Bereitgestellt";
  if (order.confirmed_for) return "Termin bestätigt";
  return order.acknowledged ? "Auftrag angenommen" : "Bestellt";
}

export function Netz() {
  const orders = useInfiniteQuery({
    queryKey: ["carrier-orders"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<Order[]>(
        "contractd",
        contractd.GET("/carrier-orders", { params: { query: { before: pageParam } } }),
      ),
    getNextPageParam: (page) => (page.length === 50 ? page.at(-1)?.subscription : undefined),
  });
  return (
    <Page title="Netzaufträge" lead="Bereitstellung und Abrechnungsbeginn für Bitstrom-Anschlüsse.">
      {orders.isPending ? (
        <Loading what="Die Netzaufträge" />
      ) : orders.isError ? (
        <Problem error={orders.error} />
      ) : orders.data.pages[0]?.length === 0 ? (
        <Empty>Es liegen keine Netzaufträge vor.</Empty>
      ) : (
        orders.data.pages.flat().map((o) => (
          <Card key={o.subscription} title={o.reference}>
            <p className="text-body text-text-2">
              {o.carrier} · Auftraggeber {o.customer_number}
            </p>
            <p className="my-2 font-semibold">{milestone(o)}</p>
            <dl className="grid grid-cols-2 gap-3 text-body sm:grid-cols-3">
              <div>
                <dt>Wunschtermin</dt>
                <dd>{date(o.requested_for)}</dd>
              </div>
              <div>
                <dt>Bestätigter Termin</dt>
                <dd>{o.confirmed_for ? date(o.confirmed_for) : "Offen"}</dd>
              </div>
              <div>
                <dt>Abrechnungsbeginn</dt>
                <dd>
                  {o.completed_on
                    ? `${date(o.completed_on)} (ERLM)`
                    : o.cancelled_on
                      ? `Entfällt · Storno am ${date(o.cancelled_on)}`
                      : "Wartet auf Erledigung"}
                </dd>
              </div>
            </dl>
          </Card>
        ))
      )}
      {orders.hasNextPage && (
        <button
          type="button"
          className="rounded-control border border-control-edge bg-surface-raised px-3.5 py-1.5 text-headline hover:bg-fill"
          disabled={orders.isFetchingNextPage}
          onClick={() => void orders.fetchNextPage()}
        >
          Weitere Aufträge laden
        </button>
      )}
    </Page>
  );
}
