import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import type { components } from "../api/billd.gen";
import { billd, ok } from "../api/client";
import { date, eur, month } from "../lib/format";
import { Badge, Button, Card, Empty, Field, Loading, Page, Problem } from "../ui/bits";

type Proposal = components["schemas"]["AgentReview"];

const states = {
  pending: "Zur Prüfung",
  approved: "Freigegeben · Ausführung ausstehend",
  completed: "Ausgeführt",
  expired: "Abgelaufen",
  rejected: "Abgelehnt",
  failed: "Ausführung fehlgeschlagen",
  stale: "Grundlage geändert",
};
const titles = {
  credit: "Gutschrift",
  "plan-switch": "Tarifwechsel",
  "dispute-answer": "Antwort auf Einwand",
};

function Effect({ p }: { p: Proposal }) {
  const a = p.action;
  if (a.kind === "credit")
    return (
      <>
        <p className="text-lg font-semibold">{eur(a.amount_cents / 100)} gutschreiben</p>
        <p>
          {p.evidence.label} · Position {a.line + 1} ·{" "}
          <Link className="text-accent underline" to="/rechnungen/$bill" params={{ bill: a.bill }}>
            Rechnung öffnen
          </Link>
        </p>
        <dl className="grid gap-1 rounded-lg bg-soft p-3 text-sm">
          <div className="flex flex-wrap justify-between gap-x-3">
            <dt>Offene Forderung</dt>
            <dd>{eur(p.evidence.due_cents == null ? null : p.evidence.due_cents / 100)}</dd>
          </div>
          <div className="flex flex-wrap justify-between gap-x-3">
            <dt>Für die Position verfügbar</dt>
            <dd>
              {eur(p.evidence.remaining_line_cents == null ? null : p.evidence.remaining_line_cents / 100)}
            </dd>
          </div>
        </dl>
      </>
    );
  if (a.kind === "plan-switch")
    return (
      <>
        <p className="text-lg font-semibold">
          {p.evidence.current?.plan} → {a.plan}
        </p>
        <p>
          Anschluss {a.subscription} · Wirksam ab {date(a.from)}
        </p>
        <p>{p.evidence.quote?.sentence}</p>
      </>
    );
  return (
    <>
      <p className="font-semibold">Nachricht an {p.evidence.recipient}</p>
      <blockquote className="whitespace-pre-wrap border-l-2 border-line pl-3">
        {p.evidence.answer?.text}
      </blockquote>
    </>
  );
}

function Review({ p: item }: { p: Proposal }) {
  const [reason, setReason] = useState("");
  const [consent, setConsent] = useState("");
  const client = useQueryClient();
  const decide = useMutation({
    mutationFn: (decision: "approve" | "reject") =>
      ok<Proposal>(
        "billd",
        billd.PUT("/agent/proposals/{id}/decision", {
          params: { path: { id: item.id } },
          body: {
            decision,
            reason: reason.trim(),
            ...(decision === "approve" && item.action.kind === "plan-switch"
              ? { consent_reference: consent.trim() }
              : {}),
          },
        }),
      ),
    onSuccess: async (updated) => {
      await client.cancelQueries({ queryKey: ["agent-proposal", updated.id] });
      client.setQueryData(["agent-proposal", updated.id], updated);
      await Promise.all([
        client.invalidateQueries({ queryKey: ["agent-proposals"] }),
        client.invalidateQueries({ queryKey: ["contact-metrics"] }),
      ]);
    },
    onError: () => client.invalidateQueries({ queryKey: ["agent-proposal", item.id] }),
  });
  const source = item.evidence.answer?.source;
  const pending = item.status === "pending";
  const locked = !reason.trim() || decide.isPending;
  return (
    <article className="grid gap-3 break-words rounded-xl border border-line bg-raise p-4">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-lg font-semibold">{titles[item.action.kind]}</h2>
        <Badge tone={pending ? "warn" : "muted"}>{states[item.status]}</Badge>
      </header>
      <p className="text-sm text-muted">
        <Link to="/konten/$account" params={{ account: item.account }} className="text-accent underline">
          Konto öffnen
        </Link>
      </p>
      <Effect p={item} />
      <p>
        <strong>Begründung</strong> {item.reason}
      </p>
      <p className="text-sm">
        Eingereicht von {item.proposer} am {date(item.created_on)} · Frist {date(item.expires_on)}
      </p>
      <details>
        <summary className="cursor-pointer font-medium">Quellen und geprüfte Angaben</summary>
        <div className="mt-3 grid gap-2">
          <p className="text-sm">
            Kontakt <code>{item.contact_id}</code> · Vorschlag <code>{item.id}</code>
          </p>
          {source?.kind === "bill" && (
            <p>
              <Link to="/rechnungen/$bill" params={{ bill: source.bill }} className="text-accent underline">
                Rechnung {source.number} öffnen
              </Link>{" "}
              · {source.system}
            </p>
          )}
          {source?.kind === "wallet" && (
            <p>
              Prepaid-Kontostand vom {date(source.as_of)} · {source.system}
            </p>
          )}
          {item.evidence.answer && (
            <ul className="grid gap-2">
              {item.evidence.answer.sentences.map((sentence) => (
                <li key={sentence.fact.field}>
                  <p>{sentence.text}</p>
                  <small>
                    Quellfeld <code>{sentence.fact.field}</code> · Wert{" "}
                    <code>
                      {sentence.fact.value} {sentence.fact.unit}
                    </code>{" "}
                    · Beleg {sentence.evidence}
                  </small>
                </li>
              ))}
            </ul>
          )}
          {item.evidence.sha256 && (
            <p>
              Versiegelte Rechnung · Prüfsumme <code className="break-all">{item.evidence.sha256}</code>
            </p>
          )}
          {item.evidence.book_hash && (
            <p>
              Geprüftes Preisbuch · Prüfsumme <code className="break-all">{item.evidence.book_hash}</code>
            </p>
          )}
          <details>
            <summary>Vollständige Quelldaten</summary>
            <pre className="mt-2 whitespace-pre-wrap break-all rounded bg-soft p-3 text-xs">
              {JSON.stringify(item.evidence, null, 2)}
            </pre>
          </details>
        </div>
      </details>
      {pending && (
        <div className="grid gap-3 border-t border-line pt-3">
          <Field label="Entscheidungsgrund" value={reason} onChange={setReason} />
          {item.action.kind === "plan-switch" && (
            <Field label="Nachweis der Kundenzustimmung" value={consent} onChange={setConsent} />
          )}
          <div className="flex flex-wrap gap-2">
            <Button
              variant="primary"
              isDisabled={locked || (item.action.kind === "plan-switch" && !consent.trim())}
              onPress={() => decide.mutate("approve")}
            >
              {item.action.kind === "dispute-answer"
                ? "Antwort zum Versand freigeben"
                : `${titles[item.action.kind]} freigeben`}
            </Button>
            <Button isDisabled={locked} onPress={() => decide.mutate("reject")}>
              Ablehnen
            </Button>
          </div>
        </div>
      )}
      {item.decider && (
        <p>
          Entscheidung von {item.decider} · {item.decision_reason}
        </p>
      )}
      {item.status === "stale" && (
        <p>
          Die Entscheidungsgrundlage hat sich geändert. Einen neuen Vorschlag mit aktuellen Belegen
          einreichen.
        </p>
      )}
      {typeof item.receipt?.reference === "string" && (
        <p className="text-sm">
          Belegreferenz <code>{item.receipt.reference}</code>
        </p>
      )}
      {typeof item.receipt?.detail === "string" && <p className="text-sm">{item.receipt.detail}</p>}
      {item.receipt != null && (
        <details>
          <summary>Ausführungsbeleg</summary>
          <pre className="whitespace-pre-wrap break-all">{JSON.stringify(item.receipt, null, 2)}</pre>
        </details>
      )}
      {decide.isSuccess && <p role="status">{states[item.status]}</p>}
      {decide.error && <Problem error={decide.error} />}
    </article>
  );
}

function ContactMetrics() {
  const [selected, setSelected] = useState("");
  const query = useQuery({
    queryKey: ["contact-metrics", selected],
    queryFn: () =>
      ok<components["schemas"]["AgentContactMetrics"]>(
        "billd",
        billd.GET("/agent/contact-metrics", { params: { query: { month: selected || undefined } } }),
      ),
  });
  const m = query.data;
  return (
    <Card title="Kontaktlösungen">
      <Field label="Eröffnungsmonat" type="month" value={selected} onChange={setSelected} />
      {query.error && <Problem error={query.error} />}
      {m && (
        <div className="mt-3 grid gap-2">
          <p>
            <strong>
              {m.confirmed_self_service} von {m.eligible}
            </strong>{" "}
            Kontakten im {month(m.month)} ohne Übergabe gelöst
            {m.self_service_percent != null && ` (${m.self_service_percent} %)`}.
          </p>
          <p>
            Nachbeobachtung {m.follow_up_days} Tage · {m.awaiting_follow_up} in Nachbeobachtung ·{" "}
            {m.unresolved} offen · {m.reopened} wiedereröffnet
          </p>
          <p>
            {m.handoffs} Übergaben · {m.human_decisions} Kontakte mit menschlicher Entscheidung
          </p>
        </div>
      )}
    </Card>
  );
}
export function Vorschlag() {
  const { ansicht } = useSearch({ from: "/vorschlaege/$id" });
  const { id } = useParams({ from: "/vorschlaege/$id" });
  const detail = useQuery({
    queryKey: ["agent-proposal", id],
    queryFn: () => ok<Proposal>("billd", billd.GET("/agent/proposals/{id}", { params: { path: { id } } })),
    refetchInterval: ({ state }) => (state.data?.status === "approved" ? 5000 : false),
  });
  return (
    <Page
      title="Vorschlag prüfen"
      actions={
        <Link to="/vorschlaege" search={{ ansicht }} className="text-accent underline">
          Zur Prüfliste
        </Link>
      }
    >
      {detail.isPending && <Loading what="Der Vorschlag" />}
      {detail.error && <Problem error={detail.error} />}
      {detail.isSuccess && <Review key={id} p={detail.data} />}
    </Page>
  );
}

export function Vorschlaege() {
  const { ansicht } = useSearch({ from: "/vorschlaege" });
  const all = ansicht === "alle";
  const queue = useInfiniteQuery({
    queryKey: ["agent-proposals", all],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<Proposal[]>(
        "billd",
        billd.GET("/agent/proposals", {
          params: { query: { before: pageParam, pending_only: !all } },
        }),
      ),
    getNextPageParam: (rows) => (rows.length === 100 ? rows.at(-1)?.id : undefined),
    refetchInterval: ({ state }) =>
      state.data?.pages.some((rows) => rows.some((p) => p.status === "approved")) ? 5000 : false,
  });
  const rows = queue.data?.pages.flat() ?? [];
  return (
    <Page
      title="Vorschläge"
      lead="Prüfen Sie Belege und Wirkung, bevor Sie einen KI-gestützten Vorschlag freigeben."
    >
      <Card
        title="Prüfliste"
        aside={
          <Button isDisabled={queue.isFetching} onPress={() => void queue.refetch()}>
            Aktualisieren
          </Button>
        }
      >
        <nav aria-label="Vorschlagsansicht" className="mb-3 flex flex-wrap gap-2">
          {(
            [
              ["Offen", undefined],
              ["Alle", "alle"],
            ] as const
          ).map(([name, view]) => (
            <Link
              key={name}
              to="/vorschlaege"
              search={{ ansicht: view }}
              activeOptions={{ exact: true }}
              className="rounded-full border border-line px-3 py-1.5 text-sm"
              activeProps={{ className: "bg-accent-soft font-semibold text-accent" }}
            >
              {name}
            </Link>
          ))}
        </nav>
        {queue.isPending && <Loading what="Die Vorschläge" />}
        {queue.error && <Problem error={queue.error} />}
        {queue.isSuccess && !rows.length && (
          <Empty>
            {all ? "Keine Vorschläge vorhanden." : "Kein Vorschlag wartet auf eine Entscheidung."}
          </Empty>
        )}
        {rows.length > 0 && (
          <ul className="divide-y divide-line">
            {rows.map((p) => (
              <li key={p.id}>
                <Link
                  to="/vorschlaege/$id"
                  params={{ id: p.id }}
                  search={{ ansicht }}
                  className="grid gap-1 rounded-lg px-2 py-3 hover:bg-soft"
                >
                  <span className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-semibold text-accent underline">
                      {titles[p.action.kind]}
                      {p.action.kind === "credit" && ` · ${eur(p.action.amount_cents / 100)}`}
                    </span>
                    <Badge tone={p.status === "pending" ? "warn" : "muted"}>{states[p.status]}</Badge>
                  </span>
                  <span>{p.reason}</span>
                  <span className="text-sm text-muted">
                    {p.proposer} ·{" "}
                    {p.status === "pending"
                      ? `Frist ${date(p.expires_on)}`
                      : `Eingereicht ${date(p.created_on)}`}
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        )}
        {queue.hasNextPage && (
          <Button isDisabled={queue.isFetchingNextPage} onPress={() => void queue.fetchNextPage()}>
            Weitere Vorschläge laden
          </Button>
        )}
      </Card>
      <ContactMetrics />
    </Page>
  );
}
