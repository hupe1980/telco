import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { billd, ok } from "../api/client";
import type { Handoff, HandoffPage } from "../api/types";
import { date, eur } from "../lib/format";
import { Badge, Button, Card, Loading, Problem, Status } from "../ui/bits";

/** Where a handover stands, as word, icon and tint. */
export function HandoffState({ h }: { h: Pick<Handoff, "state" | "blocked"> }) {
  if (h.state === "accepted") return <Badge tone="done">angenommen</Badge>;
  if (h.state === "refused") return <Badge tone="critical">abgelehnt</Badge>;
  return <Badge tone="info">{h.blocked ? "wartet auf die vorige" : "wird zugestellt"}</Badge>;
}

/** How a clerk puts a refusal right, by what was handed over. */
const REMEDY: Record<Handoff["kind"], string> = {
  holder:
    "Berichtigen Sie Name, Anschrift oder E-Mail beim Kunden: Die neuen Angaben gehen dann von selbst hinaus. Liegt es am Kontosystem, beheben Sie es dort und übergeben erneut.",
  reference:
    "Beheben Sie den Grund im Kontosystem. Bis dahin kommen Aufladungen dieses Kunden nicht von selbst an: Erfassen Sie sie beim Guthaben.",
  month:
    "Beheben Sie den Grund im Kontosystem. Danach geht dieselbe Übergabe noch einmal hinaus. Spätere Monate des Kontos warten so lange.",
  prepaid:
    "Beheben Sie den Grund im Kontosystem. Danach geht derselbe Verbrauch noch einmal hinaus. Das Guthaben des Kunden stimmt bereits.",
  credit: "Beheben Sie den Grund im Kontosystem. Danach geht dieselbe Gutschrift noch einmal hinaus.",
  compensation:
    "Beheben Sie den Grund im Kontosystem. Danach geht dieselbe Entschädigung noch einmal hinaus.",
};

/** What was handed over, where it is not a month with a page of its own. */
const KIND: Record<Handoff["kind"], string> = {
  holder: "Rechnungsempfänger",
  reference: "Verwendungszweck für Aufladungen",
  month: "Abrechnung",
  prepaid: "Verbrauch aus Guthaben",
  credit: "Gutschrift",
  compensation: "Entschädigung",
};

/** What the closed month came to, before what a credit had already given back. */
const billGross = (h: Handoff) => (Number(h.gross) + Number(h.difference)).toFixed(2);

/** What the other system said, and the way forward. */
function Next({ h }: { h: Handoff }) {
  const qc = useQueryClient();
  const retry = useMutation({
    mutationFn: () =>
      ok<Handoff>("billd", billd.POST("/handoffs/{id}/retry", { params: { path: { id: h.id } } })),
    onSettled: () => void qc.invalidateQueries(),
  });
  if (h.state === "accepted") return null;
  if (h.state === "waiting")
    return (
      <p className="text-body text-text-2">
        {h.reason
          ? `${h.reason.replace(/\.$/, "")}. telco versucht es weiter.`
          : "Wird beim nächsten Lauf zugestellt."}
      </p>
    );
  return (
    <div className="grid justify-items-start gap-2">
      <Status tone="critical">{h.reason}</Status>
      <p className="text-body text-text-2">{REMEDY[h.kind]}</p>
      {retry.isError && <Problem error={retry.error} />}
      <Button isDisabled={retry.isPending} onPress={() => retry.mutate()}>
        {retry.isPending ? "Wird gesendet …" : "Erneut übergeben"}
      </Button>
    </div>
  );
}

/** The handover of one month: its state, its lines and what the customer pays there. */
export function HandoffCard({ bill }: { bill: string }) {
  const handoff = useQuery({
    queryKey: ["handoff", bill],
    queryFn: () => ok<Handoff>("billd", billd.GET("/bills/{id}/handoff", { params: { path: { id: bill } } })),
  });
  const h = handoff.data;
  return (
    <Card title="Übergabe an das Kontosystem" aside={h && <HandoffState h={h} />}>
      {handoff.isPending && <Loading what="Die Übergabe" />}
      {handoff.isError && <Problem error={handoff.error} />}
      {h && (
        <div className="grid gap-4">
          <p className="measure text-body">
            Aus diesen Positionen macht das Kontosystem die Rechnung und führt die Zahlung.{" "}
            {h.accepted_on
              ? `Es hat die Positionen am ${date(h.accepted_on)} angenommen.`
              : `Die Positionen vom ${date(h.created_on)} sind dort noch nicht angekommen.`}
          </p>
          <Next h={h} />
          <table className="w-full text-body">
            <caption className="sr-only">Übergebene Positionen</caption>
            <thead className="text-left text-callout text-text-2">
              <tr>
                <th scope="col" className="py-1 font-normal">
                  Position
                </th>
                <th scope="col" className="hidden py-1 font-normal sm:table-cell">
                  Zeitraum
                </th>
                <th scope="col" className="py-1 text-right font-normal">
                  {h.lines[0]?.prices === "net" ? "Netto" : "Mit USt."}
                </th>
              </tr>
            </thead>
            <tbody>
              {h.lines.map((l) => (
                <tr key={l.reference} className="border-t border-separator align-baseline">
                  <td className="py-2 pr-3">
                    {l.label}
                    <span className="num block text-callout text-text-2">
                      {l.reference}
                      {l.corrects && <span className="block">korrigiert {l.corrects}</span>}
                    </span>
                  </td>
                  <td className="hidden whitespace-nowrap py-2 pr-3 sm:table-cell">
                    {date(l.from)} – {date(l.to)}
                  </td>
                  <td className="whitespace-nowrap py-2 text-right tabular-nums">{eur(l.amount)}</td>
                </tr>
              ))}
            </tbody>
            <tfoot>
              <tr className="border-t border-separator font-semibold">
                <th scope="row" className="py-2 text-left">
                  Dort zu zahlen, mit {eur(h.vat)} USt.
                </th>
                <td className="hidden sm:table-cell" />
                <td className="whitespace-nowrap py-2 text-right tabular-nums">{eur(h.gross)}</td>
              </tr>
            </tfoot>
          </table>
          {Number(h.difference) !== 0 && (
            <p className="measure text-callout text-text-2">
              Die Abrechnung lautet auf {eur(billGross(h))}. Den Unterschied hat der Kunde schon früher als
              Gutschrift erhalten.
            </p>
          )}
        </div>
      )}
    </Card>
  );
}

/** Every handover the account system has not accepted, the oldest first. */
export function useHandoffs() {
  return useInfiniteQuery({
    queryKey: ["handoffs"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam, signal }) =>
      ok<HandoffPage>("billd", billd.GET("/handoffs", { params: { query: { after: pageParam } }, signal })),
    getNextPageParam: (page) => page.next ?? undefined,
  });
}

/** One queue per account, in the order given: the first holds up the ones behind it. */
function byAccount(rows: Handoff[]): [Handoff, ...Handoff[]][] {
  const queues = new Map<string, [Handoff, ...Handoff[]]>();
  for (const h of rows) {
    const queue = queues.get(h.billing_account);
    if (queue) queue.push(h);
    else queues.set(h.billing_account, [h]);
  }
  return [...queues.values()];
}

/** What a handover is, whose, and where it stands. */
function Heading({ h }: { h: Handoff }) {
  const link = "underline decoration-separator underline-offset-4 hover:text-accent font-semibold";
  return (
    <div className="grid gap-1">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        {h.bill ? (
          <Link to="/abrechnungen/$bill" params={{ bill: h.bill }} className={`num ${link}`}>
            {h.reference}
          </Link>
        ) : (
          <Link to="/konten/$account" params={{ account: h.billing_account }} className={link}>
            {KIND[h.kind]}
          </Link>
        )}
        <HandoffState h={h} />
      </div>
      <p className="text-callout text-text-2">
        Kunde {h.customer_number}
        {h.kind !== "holder" && h.kind !== "reference" && ` · ${eur(h.gross)}`} · seit {date(h.created_on)}
      </p>
    </div>
  );
}

/** Those handovers, what a clerk must do first, and whether anything can take them. */
export function OpenHandoffs({ open }: { open: ReturnType<typeof useHandoffs> }) {
  const rows = open.data?.pages.flatMap((p) => p.items) ?? [];
  const alone = open.data?.pages[0]?.connected === false;
  if (!open.isError && !alone && rows.length === 0) return null;
  const refused = rows.filter((h) => h.state === "refused").length;
  const queues = byAccount(rows);
  return (
    <Card
      title="Übergaben an das Kontosystem"
      aside={
        <Badge tone={refused ? "critical" : "info"}>
          {refused ? `${refused} abgelehnt` : `${rows.length} ${open.hasNextPage ? "angezeigt" : "offen"}`}
        </Badge>
      }
    >
      {alone && (
        <Status tone="info">
          Es ist kein Kontosystem verbunden. Was abgerechnet ist, wartet hier und geht hinaus, sobald{" "}
          <code>TELCO_HANDOFF_URL</code> gesetzt ist.
        </Status>
      )}
      {open.isError && <Problem error={open.error} />}
      <ul className="divide-y divide-separator">
        {queues.map(([first, ...behind]) => (
          <li key={first.id} className="grid gap-2 py-4">
            <Heading h={first} />
            <Next h={first} />
            {behind.length > 0 && (
              <details>
                <summary className="cursor-pointer text-accent">
                  {behind.length === 1
                    ? "1 weitere Übergabe wartet darauf"
                    : `${behind.length} weitere Übergaben warten darauf`}
                </summary>
                <ul className="mt-2 divide-y divide-separator">
                  {behind.map((h) => (
                    <li key={h.id} className="grid gap-1 py-3">
                      <Heading h={h} />
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </li>
        ))}
      </ul>
      {open.hasNextPage && (
        <Button isDisabled={open.isFetching} onPress={() => void open.fetchNextPage()}>
          {open.isFetchingNextPage ? "Wird geladen …" : "Weitere Übergaben laden"}
        </Button>
      )}
    </Card>
  );
}
