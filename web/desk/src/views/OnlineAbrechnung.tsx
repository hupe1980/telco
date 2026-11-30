import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { components } from "../api/chargingd.gen";
import { chargingd, ok } from "../api/client";
import { date, eur, month } from "../lib/format";
import { Badge, Button, Card, Empty, Field, Loading, Page, Problem } from "../ui/bits";

import { OnlineAbgleich } from "./OnlineAbgleich";

const numbers = new Intl.NumberFormat("de-DE");
const time = new Intl.DateTimeFormat("de-DE", {
  dateStyle: "short",
  timeStyle: "medium",
  timeZone: "Europe/Berlin",
});
function deadline(value: string | number | null) {
  if (value == null) return "—";
  const d = new Date(typeof value === "number" ? value * 1000 : value);
  return Number.isFinite(d.getTime()) ? time.format(d) : "—";
}
const labels: Record<string, string> = {
  open: "Aktiv",
  opening: "Freigabe ausstehend",
  closed: "Abgeschlossen",
  released: "Abgeschlossen",
  expired: "Abgelaufen",
  grace: "Nachmeldefrist",
  late: "Nachmeldung",
  pending: "Ausstehend",
  reported: "An die Abrechnung übermittelt",
  delivered: "Übermittelt",
  matched: "Abgeglichen",
  create: "Eröffnung",
  update: "Zwischenmeldung",
  release: "Abschluss",
  expiry: "Fristablauf",
  expire: "Fristablauf",
};
const label = (v: string) => labels[v] ?? v;

function Metrics() {
  const [selected, setSelected] = useState("");
  const [showCopies, setShowCopies] = useState(false);
  const query = useQuery({
    queryKey: ["charging-metrics", selected],
    queryFn: () =>
      ok<components["schemas"]["ChargingMetrics"]>(
        "chargingd",
        chargingd.GET("/charging-metrics", { params: { query: { month: selected || undefined } } }),
      ),
  });
  return (
    <Card
      title="Deckung im Leistungsmonat"
      aside={<Field type="month" label="Leistungsmonat" value={selected} onChange={setSelected} />}
    >
      {query.isPending && <Loading what="Die Monatswerte" />}
      {query.error && <Problem error={query.error} />}
      {query.data && (
        <>
          <p className="mb-3 text-sm text-muted">
            {month(query.data.month)} · Beträge aus gemeldeter Nutzung
          </p>
          <div className="grid gap-4 sm:grid-cols-2">
            {query.data.channels.map((c) => (
              <section className="rounded-lg border border-line p-3" key={c.channel}>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h3 className="font-semibold">{c.channel === "api" ? "API-Aufrufe" : "Mobile Daten"}</h3>
                  <Badge tone={c.provisional ? "warn" : "muted"}>
                    {c.provisional ? "Vorläufig" : "Keine offenen Klärfälle"}
                  </Badge>
                </div>
                <dl className="mt-3 grid grid-cols-[1fr_auto] gap-x-2 gap-y-1 text-sm">
                  <dt>Nutzungswert</dt>
                  <dd>{eur(c.delivered_cents / 100)}</dd>
                  <dt>Aus Guthaben bezahlt</dt>
                  <dd>{eur(c.funded_cents / 100)}</dd>
                  <dt>Vom Betreiber getragen</dt>
                  <dd>{eur(c.excess_cents / 100)}</dd>
                  <dt>Noch reserviert</dt>
                  <dd>{eur(c.held_cents / 100)}</dd>
                  <dt>Fehlende Vermittlungskopien</dt>
                  <dd>{numbers.format(c.missing_copies)}</dd>
                  <dt>Offene Abgleiche</dt>
                  <dd>{numbers.format(c.unmatched_reports)}</dd>
                </dl>
                <details className="mt-3 text-sm">
                  <summary>Entscheidungen und Antwortzeit</summary>
                  <p>
                    {c.decisions} Entscheidungen · {c.refusals} Ablehnungen
                  </p>
                  {c.decisions > 0 && (
                    <p>
                      p50 {c.p50_ms ?? "—"} ms · p95 {c.p95_ms ?? "—"} ms · p99 {c.p99_ms ?? "—"} ms
                    </p>
                  )}
                </details>
              </section>
            ))}
          </div>
          <button
            type="button"
            className="mt-3 text-sm text-accent underline"
            aria-expanded={showCopies}
            onClick={() => setShowCopies(!showCopies)}
          >
            {showCopies ? "Datenabgleich schließen" : "Vermittlungsdaten abgleichen"}
          </button>
          {showCopies && <OnlineAbgleich month={query.data.month} />}
        </>
      )}
    </Card>
  );
}

function Detail({ id, unit }: { id: string; unit: string }) {
  const q = useInfiniteQuery({
    queryKey: ["charging-session", id],
    initialPageParam: undefined as number | undefined,
    getNextPageParam: (page: components["schemas"]["ChargingSessionDetail"]) => page.next ?? undefined,
    queryFn: ({ pageParam }) =>
      ok<components["schemas"]["ChargingSessionDetail"]>(
        "chargingd",
        chargingd.GET("/charging-sessions/{id}", { params: { path: { id }, query: { before: pageParam } } }),
      ),
  });
  if (q.error) return <Problem error={q.error} />;
  if (!q.data) return <Loading what="Der Verlauf" />;
  const s = q.data.pages[0];
  if (!s) return <Empty>Kein Sitzungsverlauf vorhanden.</Empty>;
  return (
    <div className="grid gap-3 border-t border-line pt-3 text-sm">
      <dl className="grid gap-1 break-words">
        <dt className="font-semibold">Tarif und Anschluss</dt>
        <dd>
          {s.book} / {s.plan} · {s.subscription}
        </dd>
        <dt className="mt-1 font-semibold">Gültig bis</dt>
        <dd>
          {deadline(s.valid_until)} · Nachmeldung bis {deadline(s.grace_until)} (Berlin)
        </dd>
      </dl>
      <ol className="grid gap-2">
        {q.data.pages
          .flatMap((page) => page.history)
          .map((h) => (
            <li key={h.sequence} className="border-l-2 border-line pl-3">
              <strong>
                {label(h.operation)} · Folge {h.sequence}
              </strong>
              <p>
                {numbers.format(h.used_units)} {unit} gemeldet · {numbers.format(h.granted_units)} {unit}{" "}
                freigegeben · {eur(h.settled_cents / 100)} bewertet
              </p>
              {h.settled_cents > 0 && (
                <p>
                  {eur(h.funded_cents / 100)} aus Guthaben · {eur(h.excess_cents / 100)} vom Betreiber
                  getragen
                </p>
              )}
              {h.journal && (
                <p>
                  Buchungsbeleg <code className="break-all">{h.journal}</code>
                </p>
              )}
              {h.report_id && (
                <p>
                  Verbrauchsnachweis <code className="break-all">{h.report_id}</code> · {label(h.correlation)}
                </p>
              )}
            </li>
          ))}
      </ol>
      {q.hasNextPage && (
        <Button isDisabled={q.isFetchingNextPage} onPress={() => void q.fetchNextPage()}>
          Ältere Meldungen laden
        </Button>
      )}
    </div>
  );
}

function Session({ s }: { s: components["schemas"]["ChargingSession"] }) {
  const [expanded, setExpanded] = useState(false);
  const unit = s.unit === "bytes" ? "Byte" : "Aufrufe";
  return (
    <article className="grid min-w-0 gap-3 rounded-xl border border-line bg-raise p-4">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold">
          {s.unit === "bytes" ? "Datensitzung" : "API-Sitzung"} · Gruppe {s.rating_group}
        </h3>
        <Badge tone={s.status === "open" ? "accent" : "muted"}>{label(s.status)}</Badge>
      </header>
      <p className="break-all text-sm text-muted">
        {date(s.day)} · Sitzung {s.id}
      </p>
      <p>
        {numbers.format(s.reported_units)} {unit} gemeldet · {numbers.format(s.used_units)} {unit} gedeckt ·{" "}
        {numbers.format(s.granted_units)} {unit} freigegeben · {eur(s.held_cents / 100)} reserviert
      </p>
      <button
        type="button"
        className="justify-self-start text-accent underline"
        aria-expanded={expanded}
        onClick={() => setExpanded(!expanded)}
      >
        {expanded ? "Verlauf schließen" : "Verlauf und Belege öffnen"}
      </button>
      {expanded && <Detail id={s.id} unit={unit} />}
    </article>
  );
}

export function OnlineAbrechnung() {
  const q = useInfiniteQuery({
    queryKey: ["charging-sessions"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<components["schemas"]["ChargingSessionPage"]>(
        "chargingd",
        chargingd.GET("/charging-sessions", { params: { query: { before: pageParam } } }),
      ),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  return (
    <Page
      title="Online-Abrechnung"
      lead="Kontingente, Verbrauch und Buchungsbelege für Prepaid-Daten und API-Aufrufe."
    >
      <Metrics />
      <section className="grid gap-3" aria-label="Abrechnungssitzungen">
        <h2 className="text-lg font-semibold">Abrechnungssitzungen</h2>
        {q.isPending && <Loading what="Die Abrechnungssitzungen" />}
        {q.error && <Problem error={q.error} />}
        {q.data?.pages[0]?.sessions.length === 0 && <Empty>Keine Abrechnungssitzungen vorhanden.</Empty>}
        {q.data?.pages.flatMap((page) => page.sessions.map((s) => <Session s={s} key={s.id} />))}
        {q.hasNextPage && (
          <Button isDisabled={q.isFetchingNextPage} onPress={() => void q.fetchNextPage()}>
            Weitere Sitzungen laden
          </Button>
        )}
      </section>
    </Page>
  );
}
