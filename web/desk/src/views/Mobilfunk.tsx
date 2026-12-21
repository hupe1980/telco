import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { components } from "../api/billd.gen";
import { billd, ok } from "../api/client";
import { date } from "../lib/format";
import { Button, Card, Empty, Loading, Page, Problem } from "../ui/bits";

type Queue = components["schemas"]["MobileHoldPage"];
type Unit = keyof Queue["held_quantities"];

const units = { bytes: "Byte", seconds: "Sekunden", messages: "SMS" };
const numbers = new Intl.NumberFormat("de-DE");
const reasons: Record<string, string> = {
  "unmapped-group": "Ratinggruppe nicht zugeordnet",
  "unknown-subscription": "Anschluss unbekannt",
  "no-active-tariff": "Kein aktiver Tarif am Nutzungstag",
  "unpriced-kind": "Nutzungsart im Tarif ohne Preis",
  "period-closed": "Abrechnungszeitraum bereits geschlossen",
  "network.unresolved": "Zugangsnetz nicht bestimmbar",
  "network.outside-profile": "Besuchtes Netz außerhalb des Tarifprofils",
  "destination.outside-profile": "Ziel außerhalb des Tarifprofils",
  "policy.date": "Keine Regel für den Nutzungstag",
};

function MapGroup({ hold }: { hold: Queue["holds"][number] }) {
  const [id] = useState(() => crypto.randomUUID());
  const [kind, setKind] = useState("");
  const [from, setFrom] = useState(hold.used_on);
  const save = useMutation({
    mutationFn: () =>
      ok(
        "billd",
        billd.PUT("/mobile-mappings/{id}", {
          params: { path: { id } },
          body: {
            source: hold.source,
            rating_group: hold.rating_group,
            unit: hold.unit,
            kind: kind.trim(),
            from,
          },
        }),
      ),
  });
  return (
    <details className="w-full text-body">
      <summary className="cursor-pointer font-semibold">Tarifzuordnung anlegen</summary>
      {save.isSuccess ? (
        <p role="status">Zuordnung gespeichert. Der Datensatz kann erneut geprüft werden.</p>
      ) : (
        <form
          className="mt-2 grid max-w-lg gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate();
          }}
        >
          <p>
            Gilt für {hold.source}, Ratinggruppe {hold.rating_group} und Einheit {units[hold.unit]} ab dem
            gewählten Tag.
          </p>
          <label className="grid gap-1">
            Nutzungsart im Preisbuch
            <input
              required
              maxLength={64}
              value={kind}
              onChange={(e) => setKind(e.target.value)}
              className="rounded-control border border-control-edge bg-surface px-3 py-2"
            />
          </label>
          <label className="grid gap-1">
            Gültig ab
            <input
              required
              type="date"
              max={hold.used_on}
              value={from}
              onChange={(e) => setFrom(e.target.value)}
              className="rounded-control border border-control-edge bg-surface px-3 py-2"
            />
          </label>
          <Button type="submit" isDisabled={!kind.trim() || save.isPending}>
            Zuordnung speichern
          </Button>
          {save.error && <Problem error={save.error} />}
        </form>
      )}
    </details>
  );
}

function ExcludeHold({ id, reason, finished }: { id: string; reason: string; finished: () => void }) {
  type Outcome = "invalid-source" | "confirmed-duplicate" | "externally-settled";
  const external = ["network.outside-profile", "destination.outside-profile", "period-closed"].includes(
    reason,
  );
  const [outcome, setOutcome] = useState<Outcome>("invalid-source");
  const [reference, setReference] = useState("");
  const exclude = useMutation({
    mutationFn: () =>
      ok(
        "billd",
        billd.PUT("/mobile-holds/{id}/disposition", {
          params: { path: { id } },
          body: { outcome, evidence: reference.trim() },
        }),
      ),
    onSuccess: finished,
  });
  return (
    <details className="w-full text-body">
      <summary className="cursor-pointer font-semibold">Beleggestützt ausschließen</summary>
      <form
        className="mt-2 grid max-w-lg gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          exclude.mutate();
        }}
      >
        <p>
          billd schließt diesen Datensatz ohne weitere Berechnung ab. Hinterlegen Sie die Belegkennung zur
          ausgewählten Entscheidung.
        </p>
        <label className="grid gap-1">
          Bestätigter Sachverhalt
          <select
            value={outcome}
            onChange={(e) => setOutcome(e.target.value as Outcome)}
            className="rounded-control border border-control-edge bg-surface px-3 py-2"
          >
            <option value="invalid-source">Von der Quelle als ungültig bestätigt</option>
            <option value="confirmed-duplicate">Als Duplikat belegt</option>
            {external && <option value="externally-settled">Extern abgerechnet und belegt</option>}
          </select>
        </label>
        <label className="grid gap-1">
          Belegkennung (UUID)
          <input
            required
            value={reference}
            onChange={(e) => setReference(e.target.value)}
            pattern="[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}"
            className="rounded-control border border-control-edge bg-surface px-3 py-2"
          />
        </label>
        <Button type="submit" isDisabled={exclude.isPending || !reference.trim()}>
          Mit Beleg ausschließen
        </Button>
        {exclude.error && <Problem error={exclude.error} />}
      </form>
    </details>
  );
}

export function Mobilfunk() {
  const [filter, setFilter] = useState({ cohort: "", source: "" });
  const cache = useQueryClient();
  const list = useInfiniteQuery({
    queryKey: ["mobile-holds", filter],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<Queue>(
        "billd",
        billd.GET("/mobile-holds", {
          params: {
            query: {
              cohort: filter.cohort || undefined,
              scope: filter.cohort ? undefined : "open",
              source: filter.source || undefined,
              after: pageParam,
            },
          },
        }),
      ),
    getNextPageParam: (page) => page.next ?? undefined,
  });
  const retry = useMutation({
    mutationFn: (id: string) =>
      ok<{ status: string; reason: string | null }>(
        "billd",
        billd.POST("/mobile-holds/{id}/retry", { params: { path: { id } } }),
      ),
    onSuccess: () => cache.invalidateQueries({ queryKey: ["mobile-holds"] }),
  });
  const [excluded, setExcluded] = useState(false);
  const page = list.data?.pages[0];
  return (
    <Page title="Mobilfunk" lead="Zurückgehaltene Nutzung prüfen und nach einer Korrektur erneut zuordnen.">
      <form
        className="flex flex-wrap items-end gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          const data = new FormData(e.currentTarget);
          retry.reset();
          setExcluded(false);
          setFilter({
            cohort: String(data.get("cohort") ?? ""),
            source: String(data.get("source") ?? "").trim(),
          });
        }}
      >
        <label className="grid gap-1 text-body">
          Eingangstag
          <input
            type="date"
            name="cohort"
            className="rounded-control border border-control-edge bg-surface px-3 py-2"
          />
        </label>
        <label className="grid gap-1 text-body">
          Quelle
          <input
            name="source"
            placeholder="Alle Quellen"
            className="rounded-control border border-control-edge bg-surface px-3 py-2"
          />
        </label>
        <Button type="submit">Anzeigen</Button>
      </form>
      {list.error && <Problem error={list.error} />}
      {list.isPending && <Loading what="Die Mobilfunknutzung" />}
      {page && (
        <>
          <Card title={page.cohort ? `Eingang vom ${date(page.cohort)}` : "Alle Eingangstage"}>
            <p>
              <strong>
                {numbers.format(page.held_records)} von {numbers.format(page.received_records)}
              </strong>{" "}
              Datensätzen offen
            </p>
            {page.oldest_held_on && (
              <p className="text-body text-text-2">Ältester offener Eingang: {date(page.oldest_held_on)}</p>
            )}
            <dl className="mt-3 flex flex-wrap gap-5">
              {Object.entries(units).map(([key, label]) => (
                <div key={key}>
                  <dt className="text-body text-text-2">{label}</dt>
                  <dd className="num">{numbers.format(BigInt(page.held_quantities[key as Unit]))}</dd>
                </div>
              ))}
            </dl>
          </Card>
          <Card title="Offene Zuordnungen">
            {excluded && <p role="status">Datensatz mit Beleg ausgeschlossen.</p>}
            {retry.error && <Problem error={retry.error} />}
            {retry.data && (
              <p role="status">
                {retry.data.status === "accepted"
                  ? "Nutzung übernommen."
                  : `Weiterhin offen: ${reasons[retry.data.reason ?? ""] ?? retry.data.reason ?? "Klärung erforderlich"}`}
              </p>
            )}
            {page.holds.length ? (
              <ul className="divide-y divide-separator">
                {list.data?.pages
                  .flatMap((p) => p.holds)
                  .map((h) => (
                    <li key={h.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
                      <div className="min-w-0">
                        <strong className="break-words">
                          {h.source} · Gruppe {h.rating_group}
                        </strong>
                        <p>{reasons[h.reason] ?? h.reason}</p>
                        <p className="text-body text-text-2">
                          {date(h.used_on)} · {numbers.format(BigInt(h.quantity))} {units[h.unit]}
                        </p>
                        <code className="break-all text-callout">{h.id}</code>
                      </div>
                      <Button
                        isDisabled={retry.isPending}
                        onPress={() => {
                          setExcluded(false);
                          retry.mutate(h.id);
                        }}
                      >
                        Erneut prüfen
                      </Button>
                      {h.reason === "unmapped-group" && <MapGroup hold={h} />}
                      <ExcludeHold
                        id={h.id}
                        reason={h.reason}
                        finished={() => {
                          retry.reset();
                          setExcluded(true);
                          void cache.invalidateQueries({ queryKey: ["mobile-holds"] });
                        }}
                      />
                    </li>
                  ))}
              </ul>
            ) : (
              <Empty>Keine offenen Zuordnungen für diese Auswahl.</Empty>
            )}
            {list.hasNextPage && (
              <Button isDisabled={list.isFetchingNextPage} onPress={() => void list.fetchNextPage()}>
                Weitere Zuordnungen laden
              </Button>
            )}
          </Card>
        </>
      )}
    </Page>
  );
}
