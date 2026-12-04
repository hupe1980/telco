import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { billd, contractd, ok } from "../api/client";
import type { HoldPage, OpenHold, Status } from "../api/types";
import { date, month } from "../lib/format";
import { Badge, Button, Card, Empty, Loading, Page, Problem } from "../ui/bits";
import { EmailDialog } from "../ui/dialogs";

const REASONS: Record<string, string> = {
  "bill.einvoice-invalid": "Die E-Rechnung wäre ungültig",
  "bill.no-einvoice": "Geschäftskunde ohne Weg für die E-Rechnung",
  "bill.unknown-book": "Das Preisbuch ist nicht geladen",
  "bill.mixed-prices": "Brutto- und Nettopreisbuch an einem Konto",
  "document.payment-invalid": "Die Zahlungsangaben sind unvollständig",
  "document.issuer-invalid": "Die Betreiberangaben sind unvollständig",
};

/** What a fix asks for, in words. */
const FIELDS: Record<string, string> = {
  invoice_email: "Die Rechnungs-E-Mail fehlt",
  buyer_reference: "Die Leitweg-ID fehlt",
  book_version: "Das Preisbuch ist nicht geladen",
};

function HoldRow({ h, onFixed }: { h: OpenHold; onFixed: () => void }) {
  return (
    <li className="grid gap-3 py-4 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-start">
      <div className="min-w-0">
        <p className="text-xs font-medium text-muted">
          {month(h.period)} · {h.customer_number}
        </p>
        <Link
          to="/konten/$account"
          params={{ account: h.billing_account }}
          className="mt-1 inline-block font-semibold underline decoration-line underline-offset-4 hover:text-accent"
        >
          {h.name}
        </Link>
        <p className="mt-1 text-sm">{(h.fix && FIELDS[h.fix.field]) ?? REASONS[h.code] ?? h.code}</p>
        <details className="mt-2 text-xs text-muted">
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
      {h.fix?.field === "invoice_email" && (
        <div>
          <EmailDialog account={h.billing_account} current={null} label="E-Mail eintragen" onDone={onFixed} />
        </div>
      )}
    </li>
  );
}

export function Eingang() {
  const qc = useQueryClient();
  const holds = useInfiniteQuery({
    queryKey: ["holds"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam, signal }) => {
      const request = billd.GET("/holds", { params: { query: { after: pageParam } }, signal });
      return ok<HoldPage>("billd", request);
    },
    getNextPageParam: (page) => page.next ?? undefined,
  });
  // A new hold for the same account-month can move it across a live cursor.
  const byMonth = new Map<string, OpenHold>();
  for (const page of holds.data?.pages ?? []) {
    for (const row of page.items) byMonth.set(`${row.billing_account}/${row.period}`, row);
  }
  const rows = [...byMonth.values()];
  const health = useQuery({
    queryKey: ["status", "contractd"],
    queryFn: () => ok<Status>("contractd", contractd.GET("/status")),
  });
  const behind = (health.data?.subscribers ?? []).filter((s) => s.pending > 0 || s.paused);
  const refreshing = holds.isFetching || health.isFetching;
  const clear =
    !refreshing &&
    holds.isSuccess &&
    rows.length === 0 &&
    health.isSuccess &&
    health.data.status === "ok" &&
    behind.length === 0;
  return (
    <Page
      title="Eingang"
      lead={
        clear
          ? "Nichts offen. Keine Rechnung wartet, keine Zustellung steht aus."
          : "Wartende Rechnungen und ausstehende Ereigniszustellungen."
      }
      actions={
        <Button
          onPress={() => {
            void holds.refetch();
            void health.refetch();
          }}
          isDisabled={refreshing}
        >
          {refreshing ? "Wird aktualisiert …" : "Stand aktualisieren"}
        </Button>
      }
    >
      <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <Card
          title="Wartende Rechnungen"
          aside={
            holds.data && (
              <Badge tone={rows.length ? "warn" : "ok"}>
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
              <Empty>Keine Rechnung wartet.</Empty>
            ) : (
              <ul className="divide-y divide-line">
                {rows.map((h) => (
                  <HoldRow
                    key={`${h.billing_account}-${h.period}`}
                    h={h}
                    onFixed={() => void qc.invalidateQueries()}
                  />
                ))}
              </ul>
            ))}
          {holds.hasNextPage && (
            <Button isDisabled={holds.isFetching} onPress={() => void holds.fetchNextPage()}>
              {holds.isFetchingNextPage ? "Wird geladen …" : "Weitere Sperren laden"}
            </Button>
          )}
        </Card>
        <Card title="Ereigniszustellung">
          {health.isPending && <Loading what="Der Zustellstatus" />}
          {health.isError && <Problem error={health.error} />}
          {health.isSuccess && health.data.status === "degraded" && (
            <p className="mb-2 text-sm text-warn">Der Zustellstatus ist eingeschränkt.</p>
          )}
          {health.isSuccess &&
            ((health.data.subscribers ?? []).length === 0 ? (
              health.data.status === "ok" && <Empty>Keine Abonnenten eingerichtet.</Empty>
            ) : (
              <ul className="divide-y divide-line">
                {(health.data.subscribers ?? []).map((s) => (
                  <li key={s.subscriber} className="flex flex-wrap items-center justify-between gap-2 py-2">
                    <span className="font-mono text-sm">{s.subscriber}</span>
                    {s.paused ? (
                      <Badge tone="warn">pausiert{s.last_error ? ` · ${s.last_error}` : ""}</Badge>
                    ) : s.pending > 0 ? (
                      <Badge tone="warn">
                        {s.pending} offen{s.last_error ? ` · ${s.last_error}` : ""}
                      </Badge>
                    ) : (
                      <Badge tone="ok">zugestellt</Badge>
                    )}
                  </li>
                ))}
              </ul>
            ))}
          {health.isSuccess && behind.length > 0 && (
            <Link to="/webhooks" className="mt-3 inline-block text-sm font-medium text-accent underline">
              Zustellung prüfen
            </Link>
          )}
        </Card>
      </div>
    </Page>
  );
}
