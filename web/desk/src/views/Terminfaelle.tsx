import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import { contractd, ok } from "../api/client";
import { date, eur } from "../lib/format";
import { action, Badge, Button, Card, Empty, Loading, Page, Problem, Status } from "../ui/bits";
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
      tone={state === "approved" ? "done" : state === "review" || state === "proposed" ? "info" : undefined}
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
        <Link className={action.primary} to="/terminfaelle/neu">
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
          <ul className="divide-y divide-separator">
            {list.data.pages.flat().map((item) => (
              <li key={item.id}>
                <Link
                  className="flex flex-wrap items-center justify-between gap-3 rounded-control px-1 py-3 hover:bg-fill"
                  to="/terminfaelle/$id"
                  params={{ id: item.id }}
                >
                  <div className="grid min-w-0 gap-1">
                    <span className="font-semibold text-accent">{item.tariff_reference}</span>
                    <span className="break-all num text-callout text-text-2">{item.id}</span>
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

/** Whether the approved credit has reached the account system. */
function CreditStatus({ item }: { item: Case }) {
  return (
    <Card title="Gutschrift">
      {item.booking_status === "posted" ? (
        <>
          <p className="font-semibold">{eur(item.amount ?? "0")} an das Kontosystem übergeben</p>
          <p className="break-all num text-body text-text-2">{item.reference}</p>
        </>
      ) : (
        <p role="status">
          {item.booking_status === "unavailable"
            ? "Freigegeben. Der Stand im Kontosystem ist derzeit nicht abrufbar."
            : "Freigegeben. Das Kontosystem hat die Gutschrift noch nicht angenommen."}
        </p>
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
        <ol className="divide-y divide-separator">
          {item.evidence.map((e) => (
            <li key={JSON.stringify([e.actor, e.source, e.id])} className="grid gap-1 py-3 first:pt-0">
              <h3 className="font-semibold">
                {names[e.kind]} · {date(e.data.on)}
              </h3>
              {e.data.performer && <p className="break-words text-body">{e.data.performer}</p>}
              {(e.data.from || e.data.until) && (
                <p className="text-body">
                  Zeitfenster: {e.data.from ?? "offen"} – {e.data.until ?? "offen"} Uhr
                </p>
              )}
              {e.kind === "called-off" && (
                <p className="text-body">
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
                <p className="text-body">
                  Zeitfenster: {e.data.half_day === "morning" ? "vormittags" : "nachmittags"}
                </p>
              )}
              {e.data.responsible && (
                <p className="text-body">Gemeldete Verantwortung: {parties[e.data.responsible]}</p>
              )}
              {e.data.disputed && <Status tone="critical">Verantwortung strittig</Status>}
              {e.data.reason && <p className="break-words text-body">{e.data.reason}</p>}
              <details className="text-body text-text-2">
                <summary className="cursor-pointer">Herkunft des Nachweises</summary>
                <p className="break-all">
                  Erfasst am {date(e.recorded_on)} · Quelle: {e.source} · Schlüssel: {e.actor}
                </p>
                <p className="break-all">
                  Meldungstyp: <span className="num">{e.type}</span>
                  {e.data.appointment && (
                    <>
                      {" "}
                      · Besuch beim Absender: <span className="num">{e.data.appointment}</span>
                    </>
                  )}
                </p>
                <p className="break-all num">{e.id}</p>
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
    refetchInterval: (query) =>
      query.state.data?.approved_on && query.state.data.booking_status !== "posted" ? 5000 : false,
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
            <dl className="grid gap-3 text-body sm:grid-cols-2">
              <div>
                <dt className="text-text-2">Vertraglicher Monatspreis</dt>
                <dd>{eur(item.monthly_fee)}</dd>
              </div>
              <div>
                <dt className="text-text-2">Abrechnungskonto</dt>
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
                <dt className="text-text-2">Besuchs-ID</dt>
                <dd className="break-all num">{item.id}</dd>
              </div>
              <div>
                <dt className="text-text-2">Anschluss-ID</dt>
                <dd className="break-all num">{item.subscription}</dd>
              </div>
              <div>
                <dt className="text-text-2">Eröffnet</dt>
                <dd>
                  {date(item.registered_on)} · {item.registered_by}
                </dd>
              </div>
              <div>
                <dt className="text-text-2">Meldeschlüssel</dt>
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
                    <p className="text-body">Besuchstag: {date(item.decision.incident_on)}</p>
                  )}
                  <p className="my-2 break-words">{item.decision.reason}</p>
                  <p className="text-body text-text-2">
                    Entschieden am {date(item.decision.decided_on)} durch {item.decision.actor}
                  </p>
                </Card>
              )}
            </div>
            <div className="grid min-w-0 gap-4">
              {item.amount && (
                <Card
                  title={item.state === "approved" ? "Freigegebene Entschädigung" : "Entschädigungsvorschlag"}
                >
                  <p className="text-title1 font-semibold">{eur(item.amount)}</p>
                  <p className="mb-3 text-body">
                    {item.rule === "DE-TKG-58-4-appointment" ? (
                      <>
                        20 % von {eur(item.monthly_fee)} Monatspreis, mindestens 10,00 € je versäumtem Termin
                        (§ 58 Abs. 4 TKG).
                      </>
                    ) : (
                      <>§ 58 Abs. 4 TKG · Monatspreis {eur(item.monthly_fee)}</>
                    )}
                  </p>
                  {item.rule && <p className="break-all num text-callout text-text-2">{item.rule}</p>}
                  {item.approved_on && (
                    <p className="mt-3 text-body">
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
                <CreditStatus item={item} />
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
