import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import type { components } from "../api/accountingd.gen";
import { ApiError, accountingd, contractd, ok } from "../api/client";
import { date, eur } from "../lib/format";
import { Badge, Button, Card, Empty, Loading, Page, Problem } from "../ui/bits";
import {
  type Case,
  calledOff,
  cancellers,
  DecisionForm,
  EvidenceForm,
  names,
  parties,
} from "./terminfaelle/forms";

const states = {
  "awaiting-evidence": "Nachweis ausstehend",
  review: "Klärung erforderlich",
  proposed: "Zur Freigabe",
  closed: "Abgeschlossen",
  approved: "Freigegeben",
} as const;

function StateBadge({ state }: { state: Case["state"] }) {
  return (
    <Badge
      tone={
        state === "review" ? "warn" : state === "approved" ? "ok" : state === "proposed" ? "accent" : "muted"
      }
    >
      {states[state]}
    </Badge>
  );
}

export function Terminfaelle() {
  const list = useInfiniteQuery({
    queryKey: ["appointment-cases"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<Case[]>(
        "contractd",
        contractd.GET("/appointment-cases", { params: { query: { before: pageParam } } }),
      ),
    getNextPageParam: (page) => (page.length === 50 ? page.at(-1)?.id : undefined),
  });
  return (
    <Page
      title="Terminfälle"
      lead="Service- und Installationstermine prüfen und Entschädigungen freigeben."
      actions={
        <Link
          className="rounded-full bg-accent px-4 py-2 text-sm font-medium text-paper"
          to="/terminfaelle/neu"
        >
          Terminfall eröffnen
        </Link>
      }
    >
      {list.isError ? (
        <Problem error={list.error} />
      ) : list.isPending ? (
        <Loading what="Fallliste" />
      ) : !list.data.pages[0]?.length ? (
        <Empty>Es liegen keine Terminfälle vor.</Empty>
      ) : (
        <Card title="Fallliste">
          <ul className="divide-y divide-line">
            {list.data.pages.flat().map((item) => (
              <li key={item.id}>
                <Link
                  className="flex flex-wrap items-center justify-between gap-3 rounded-lg px-1 py-3 hover:bg-soft"
                  to="/terminfaelle/$id"
                  params={{ id: item.id }}
                >
                  <div className="grid min-w-0 gap-1">
                    <span className="font-semibold text-accent">{item.tariff_reference}</span>
                    <span className="break-all font-mono text-xs text-muted">{item.id}</span>
                  </div>
                  <div className="flex items-center gap-3">
                    {item.amount && <strong>{eur(item.amount)}</strong>}
                    <StateBadge state={item.state} />
                  </div>
                </Link>
              </li>
            ))}
          </ul>
        </Card>
      )}
      {list.hasNextPage && (
        <div>
          <Button onPress={() => void list.fetchNextPage()} isDisabled={list.isFetchingNextPage}>
            Weitere Fälle laden
          </Button>
        </div>
      )}
    </Page>
  );
}

function CreditStatus({ id }: { id: string }) {
  const credit = useQuery({
    queryKey: ["appointment-credit", id],
    queryFn: async () => {
      try {
        return await ok<components["schemas"]["CompensationReceipt"]>(
          "accountingd",
          accountingd.GET("/appointment-credits/{id}", { params: { path: { id } } }),
        );
      } catch (e) {
        if (e instanceof ApiError && e.status === 404) return null;
        throw e;
      }
    },
    refetchInterval: (query) => (query.state.data === null ? 5000 : false),
    retry: false,
  });
  return (
    <Card title="Buchung">
      {credit.error ? (
        <Problem error={credit.error} />
      ) : credit.isPending ? (
        <Loading what="Buchungsstatus" />
      ) : credit.data ? (
        <>
          <p className="font-semibold">{eur(credit.data.amount)} gutgeschrieben</p>
          <p className="break-all font-mono text-sm text-muted">{credit.data.reference}</p>
        </>
      ) : (
        <p role="status">Freigegeben. Die Buchung im Journal steht aus.</p>
      )}
    </Card>
  );
}

function EvidenceList({ item }: { item: Case }) {
  return (
    <Card title="Nachweise">
      {!item.evidence.length ? (
        <p>Es wurden noch keine Nachweise erfasst.</p>
      ) : (
        <ol className="divide-y divide-line">
          {item.evidence.map((e) => (
            <li key={JSON.stringify([e.actor, e.source, e.id])} className="grid gap-1 py-3 first:pt-0">
              <h3 className="font-semibold">
                {names[e.kind]} · {date(e.data.on)}
              </h3>
              {e.data.performer && <p className="break-words text-sm">{e.data.performer}</p>}
              {(e.data.from || e.data.until) && (
                <p className="text-sm">
                  Zeitfenster: {e.data.from ?? "offen"} – {e.data.until ?? "offen"} Uhr
                </p>
              )}
              {e.kind === "called-off" && (
                <p className="text-sm">
                  Abgesagt durch {e.data.by ? cancellers[e.data.by] : "unbekannt"}
                  {e.data.cancelled_at ? (
                    <>
                      {" "}
                      am <time dateTime={e.data.cancelled_at}>{calledOff(e.data.cancelled_at)}</time> Uhr
                    </>
                  ) : (
                    " · Zeitpunkt unbekannt"
                  )}
                </p>
              )}
              {e.data.half_day && (
                <p className="text-sm">
                  Zeitfenster: {e.data.half_day === "morning" ? "vormittags" : "nachmittags"}
                </p>
              )}
              {e.data.responsible && (
                <p className="text-sm">Gemeldete Verantwortung: {parties[e.data.responsible]}</p>
              )}
              {e.data.disputed && <p className="text-sm font-semibold text-warn">Verantwortung strittig</p>}
              {e.data.reason && <p className="break-words text-sm">{e.data.reason}</p>}
              <details className="text-sm text-muted">
                <summary className="cursor-pointer">Herkunft des Nachweises</summary>
                <p className="break-all">
                  Erfasst am {date(e.recorded_on)} · Quelle: {e.source} · Schlüssel: {e.actor}
                </p>
                <p className="break-all">
                  Meldungstyp: <span className="font-mono">{e.type}</span>
                  {e.data.appointment && (
                    <>
                      {" "}
                      · Besuch beim Absender: <span className="font-mono">{e.data.appointment}</span>
                    </>
                  )}
                </p>
                <p className="break-all font-mono">{e.id}</p>
              </details>
            </li>
          ))}
        </ol>
      )}
    </Card>
  );
}

export function Terminfall() {
  const { id } = useParams({ from: "/terminfaelle/$id" });
  const cache = useQueryClient();
  const result = useQuery({
    queryKey: ["appointment-case", id],
    queryFn: () =>
      ok<Case>("contractd", contractd.GET("/appointment-cases/{id}", { params: { path: { id } } })),
    retry: false,
  });
  const update = (item: Case) => {
    cache.setQueryData(["appointment-case", item.id], item);
    void cache.invalidateQueries({ queryKey: ["appointment-cases"] });
  };
  const approve = useMutation({
    mutationFn: () =>
      ok<Case>("contractd", contractd.POST("/appointment-cases/{id}/approval", { params: { path: { id } } })),
    onSuccess: update,
  });
  const item = result.data;
  return (
    <Page
      title="Terminfall"
      actions={
        <Link to="/terminfaelle" className="text-accent underline">
          Zur Fallliste
        </Link>
      }
    >
      {result.error ? (
        <Problem error={result.error} />
      ) : !item ? (
        <Loading what="Der Terminfall" />
      ) : (
        <>
          <Card title={item.tariff_reference} aside={<StateBadge state={item.state} />}>
            <dl className="grid gap-3 text-sm sm:grid-cols-2">
              <div>
                <dt className="text-muted">Vertraglicher Monatspreis</dt>
                <dd>{eur(item.monthly_fee)}</dd>
              </div>
              <div>
                <dt className="text-muted">Abrechnungskonto</dt>
                <dd>
                  <Link
                    className="break-all text-accent underline"
                    to="/konten/$account"
                    params={{ account: item.account }}
                  >
                    {item.account}
                  </Link>
                </dd>
              </div>
              <div>
                <dt className="text-muted">Besuchs-ID</dt>
                <dd className="break-all font-mono">{item.id}</dd>
              </div>
              <div>
                <dt className="text-muted">Anschluss-ID</dt>
                <dd className="break-all font-mono">{item.subscription}</dd>
              </div>
              <div>
                <dt className="text-muted">Eröffnet</dt>
                <dd>
                  {date(item.registered_on)} · {item.registered_by}
                </dd>
              </div>
              <div>
                <dt className="text-muted">Meldeschlüssel</dt>
                <dd>{item.sender}</dd>
              </div>
            </dl>
          </Card>
          <div className="grid items-start gap-4 lg:grid-cols-2">
            <div className="grid min-w-0 gap-4">
              <EvidenceList item={item} />
              {item.decision && (
                <Card title="Entscheidung">
                  <p>
                    {item.decision.provider_responsible
                      ? "Anbieter hat den Termin versäumt, Kunde hat dies nicht zu vertreten"
                      : "Voraussetzungen für eine Terminentschädigung fehlen"}
                  </p>
                  {item.decision.incident_on && (
                    <p className="text-sm">Besuchstag: {date(item.decision.incident_on)}</p>
                  )}
                  <p className="my-2 break-words">{item.decision.reason}</p>
                  <p className="text-sm text-muted">
                    Entschieden am {date(item.decision.decided_on)} durch {item.decision.actor}
                  </p>
                </Card>
              )}
            </div>
            <div className="grid min-w-0 gap-4">
              {item.amount && (
                <Card
                  title={item.state === "approved" ? "Freigegebene Entschädigung" : "Entschädigungsvorschlag"}
                  tone="accent"
                >
                  <p className="text-2xl font-semibold">{eur(item.amount)}</p>
                  <p className="mb-3 text-sm">
                    {item.rule === "DE-TKG-58-4-appointment" ? (
                      <>
                        20 % von {eur(item.monthly_fee)} Monatspreis, mindestens 10,00 € je versäumtem Termin
                        (§ 58 Abs. 4 TKG).
                      </>
                    ) : (
                      <>§ 58 Abs. 4 TKG · Monatspreis {eur(item.monthly_fee)}</>
                    )}
                  </p>
                  {item.rule && <p className="break-all font-mono text-xs text-muted">{item.rule}</p>}
                  {item.approved_on && (
                    <p className="mt-3 text-sm">
                      Freigegeben am {date(item.approved_on)} durch {item.approved_by}
                    </p>
                  )}
                  {item.state === "proposed" && (
                    <div className="mt-3">
                      <Button
                        variant="primary"
                        isDisabled={approve.isPending}
                        onPress={() => approve.mutate()}
                      >
                        Gutschrift über {eur(item.amount)} freigeben
                      </Button>
                    </div>
                  )}
                  {approve.error && <Problem error={approve.error} />}
                </Card>
              )}
              {item.state === "approved" ? (
                <CreditStatus id={id} />
              ) : (
                <>
                  {item.state === "review" && <DecisionForm item={item} update={update} />}
                  <EvidenceForm key={id} id={id} update={update} />
                </>
              )}
            </div>
          </div>
        </>
      )}
    </Page>
  );
}
