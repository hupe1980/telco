import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { billd, contractd, ok } from "../api/client";
import type { HoldPage, OpenHold, Status as ServiceStatus } from "../api/types";
import { date, month } from "../lib/format";
import { Badge, Button, Card, Empty, Loading, Page, Problem, Status } from "../ui/bits";
import { OpenHandoffs, useHandoffs } from "./Uebergabe";

const REASONS: Record<string, string> = {
  "bill.unknown-book": "Das Preisbuch ist nicht geladen",
  "bill.mixed-prices": "Brutto- und Nettopreisbuch an einem Konto",
  "prepaid.pending": "Der Verbrauch aus Guthaben ist noch nicht gebucht",
  "mobile.usage-held": "Mobilfunknutzung ist noch keinem Tarif zugeordnet",
  "handoff.vat-unsupported": "Eine Position ohne Umsatzsteuer lässt sich nicht übergeben",
  "handoff.too-large": "Der Monat hat zu viele Positionen für eine Übergabe",
  "handoff.incomplete": "Die Übergabe an das Kontosystem ist unvollständig",
};

/** What a fix asks for, in words. */
const FIELDS: Record<string, string> = {
  book_version: "Das Preisbuch ist nicht geladen",
};

function HoldRow({ h }: { h: OpenHold }) {
  return (
    <li className="py-4">
      <div className="min-w-0">
        <p className="text-callout font-semibold text-text-2">
          {month(h.period)} · {h.customer_number}
        </p>
        <Link
          to="/konten/$account"
          params={{ account: h.billing_account }}
          className="mt-1 inline-block font-semibold underline decoration-separator underline-offset-4 hover:text-accent"
        >
          {h.name}
        </Link>
        <p className="mt-1 text-body">{(h.fix && FIELDS[h.fix.field]) ?? REASONS[h.code] ?? h.code}</p>
        <details className="mt-2 text-callout text-text-2">
          <summary className="w-fit cursor-pointer">Nachweis zur Sperre</summary>
          <dl className="mt-2 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
            <dt>Seit</dt>
            <dd>{date(h.since)}</dd>
            <dt>Grund</dt>
            <dd>{REASONS[h.code] ?? h.code}</dd>
            {h.fix && (
              <>
                <dt>Feld</dt>
                <dd>
                  <code>{h.fix.field}</code>
                </dd>
              </>
            )}
            {h.rules.length > 0 && (
              <>
                <dt>Regeln</dt>
                <dd>{h.rules.join(", ")}</dd>
              </>
            )}
          </dl>
        </details>
      </div>
    </li>
  );
}

export function Eingang() {
  const holds = useInfiniteQuery({
    queryKey: ["holds"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam, signal }) => {
      const request = billd.GET("/holds", { params: { query: { after: pageParam } }, signal });
      return ok<HoldPage>("billd", request);
    },
    getNextPageParam: (page) => page.next ?? undefined,
  });
  const handoffs = useHandoffs();
  // A new hold for the same account-month can move it across a live cursor.
  const byMonth = new Map<string, OpenHold>();
  for (const page of holds.data?.pages ?? []) {
    for (const row of page.items) byMonth.set(`${row.billing_account}/${row.period}`, row);
  }
  const rows = [...byMonth.values()];
  const health = useQuery({
    queryKey: ["status", "contractd"],
    queryFn: () => ok<ServiceStatus>("contractd", contractd.GET("/status")),
  });
  const behind = (health.data?.subscribers ?? []).filter((s) => s.pending > 0 || s.paused);
  const refreshing = holds.isFetching || health.isFetching || handoffs.isFetching;
  const clear =
    !refreshing &&
    holds.isSuccess &&
    rows.length === 0 &&
    handoffs.data?.pages[0]?.items.length === 0 &&
    handoffs.data.pages[0].connected &&
    health.isSuccess &&
    health.data.status === "ok" &&
    behind.length === 0;
  return (
    <Page
      title="Eingang"
      lead={
        clear
          ? "Nichts offen. Kein Monat wartet, keine Zustellung steht aus."
          : handoffs.data?.pages[0]?.items.length
            ? "Wartende Monate, offene Übergaben und ausstehende Ereigniszustellungen."
            : "Wartende Monate und ausstehende Ereigniszustellungen."
      }
      actions={
        <Button
          onPress={() => {
            void holds.refetch();
            void handoffs.refetch();
            void health.refetch();
          }}
          isDisabled={refreshing}
        >
          {refreshing ? "Wird aktualisiert …" : "Stand aktualisieren"}
        </Button>
      }
    >
      <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <div className="grid gap-4">
          <OpenHandoffs open={handoffs} />
          <Card
            title="Wartende Monate"
            aside={
              holds.data && (
                <Badge tone={rows.length ? "info" : "done"}>
                  {rows.length}
                  {holds.hasNextPage ? " angezeigt" : ""}
                </Badge>
              )
            }
          >
            {holds.isPending && <Loading what="Die Liste" />}
            {holds.isError && <Problem error={holds.error} />}
            {holds.data &&
              (rows.length === 0 ? (
                <Empty>Kein Monat wartet.</Empty>
              ) : (
                <ul className="divide-y divide-separator">
                  {rows.map((h) => (
                    <HoldRow key={`${h.billing_account}-${h.period}`} h={h} />
                  ))}
                </ul>
              ))}
            {holds.hasNextPage && (
              <Button isDisabled={holds.isFetching} onPress={() => void holds.fetchNextPage()}>
                {holds.isFetchingNextPage ? "Wird geladen …" : "Weitere Sperren laden"}
              </Button>
            )}
          </Card>
        </div>
        <Card title="Ereigniszustellung">
          {health.isPending && <Loading what="Der Zustellstatus" />}
          {health.isError && <Problem error={health.error} />}
          {health.isSuccess && health.data.status === "degraded" && (
            <Status tone="critical">Der Zustellstatus ist eingeschränkt.</Status>
          )}
          {health.isSuccess &&
            ((health.data.subscribers ?? []).length === 0 ? (
              health.data.status === "ok" && <Empty>Keine Abonnenten eingerichtet.</Empty>
            ) : (
              <ul className="divide-y divide-separator">
                {(health.data.subscribers ?? []).map((s) => (
                  <li key={s.subscriber} className="flex flex-wrap items-center justify-between gap-2 py-2">
                    <span className="num text-body">{s.subscriber}</span>
                    {s.paused ? (
                      <Badge tone="critical">pausiert{s.last_error ? ` · ${s.last_error}` : ""}</Badge>
                    ) : s.pending > 0 ? (
                      <Badge tone="info">
                        {s.pending} offen{s.last_error ? ` · ${s.last_error}` : ""}
                      </Badge>
                    ) : (
                      <Badge tone="done">zugestellt</Badge>
                    )}
                  </li>
                ))}
              </ul>
            ))}
          {health.isSuccess && behind.length > 0 && (
            <Link to="/webhooks" className="mt-3 inline-block text-body font-semibold text-accent underline">
              Zustellung prüfen
            </Link>
          )}
        </Card>
      </div>
    </Page>
  );
}
