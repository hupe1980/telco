import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import { useState } from "react";
import { contractd, ok } from "../api/client";
import type { components } from "../api/contractd.gen";
import { date, eur } from "../lib/format";
import { Badge, Button, Card, Empty, Loading, Page, Problem } from "../ui/bits";
import { ClaimForm } from "./stoerungen/ClaimForm";
import { ClaimLookup } from "./stoerungen/ClaimLookup";
import { ReviewForm } from "./stoerungen/forms";

type Case = components["schemas"]["OutageCase"];
const states: Record<Case["state"], string> = {
  reported: "Störung gemeldet",
  received: "Antrag eingegangen",
  review: "Nachweise prüfen",
  proposed: "Zur Freigabe",
  zero: "Keine Gutschrift",
  external: "Einzelfall klären",
  pending: "Gutschrift freigegeben",
  posted: "Gebucht",
};
const stateLabel = (item: Pick<Case, "state" | "external_settled">) =>
  item.external_settled ? "Extern ausgeglichen" : states[item.state];
const money = (cents: number) => eur(cents / 100);
export function Stoerungen() {
  const list = useInfiniteQuery({
    queryKey: ["outage-cases"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<components["schemas"]["OutageQueue"]>(
        "contractd",
        contractd.GET("/outage-cases", { params: { query: { after: pageParam } } }),
      ),
    getNextPageParam: (page) => page.next ?? undefined,
  });
  return (
    <Page
      title="Störungsfälle"
      lead="Anträge auf Ausfallentschädigung prüfen und belegte Gutschriften freigeben."
    >
      <ClaimLookup />
      {list.error ? (
        <Problem error={list.error} />
      ) : list.isPending ? (
        <Loading what="Fallliste" />
      ) : !list.data.pages[0]?.cases.length ? (
        <Empty>Es liegen keine Störungsfälle vor.</Empty>
      ) : (
        <Card title="Fallliste">
          <ul className="divide-y divide-separator">
            {list.data.pages
              .flatMap((page) => page.cases)
              .map((item) => (
                <li key={item.id}>
                  <Link
                    to="/stoerungen/$id"
                    params={{ id: item.id }}
                    className="flex flex-wrap items-center justify-between gap-3 rounded-control px-1 py-3 hover:bg-fill"
                  >
                    <div className="grid gap-1">
                      <strong>Ausfall vom {date(item.reported_on)}</strong>
                      <span className="break-all num text-callout text-text-2">
                        Anschluss {item.subscription}
                      </span>
                      {item.owner && (
                        <span className="text-body">
                          {item.owner}
                          {item.reason && ` · ${item.reason}`}
                        </span>
                      )}
                    </div>
                    <Badge tone={item.state === "review" || item.state === "external" ? "info" : undefined}>
                      {stateLabel(item)}
                    </Badge>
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
export function Stoerungsfall() {
  const { id } = useParams({ from: "/stoerungen/$id" });
  const client = useQueryClient();
  const [notice, setNotice] = useState("");
  const query = useQuery({
    queryKey: ["outage-case", id],
    queryFn: () =>
      ok<Case>("contractd", contractd.GET("/outage-cases/{case}", { params: { path: { case: id } } })),
    retry: false,
  });
  const item = query.data;
  const update = (message: string) => {
    setNotice(message);
    void client.invalidateQueries({ queryKey: ["outage-cases"] });
    void query.refetch();
  };
  const approve = useMutation({
    mutationFn: (revision: number) =>
      ok(
        "contractd",
        contractd.POST("/outage-cases/{case}/approval", {
          params: { path: { case: id } },
          body: { expected_revision: revision },
        }),
      ),
    onSuccess: () => update("Gutschrift freigegeben."),
  });
  return (
    <Page
      title="Störungsfall"
      actions={
        <Link to="/stoerungen" className="text-accent">
          Zur Fallliste
        </Link>
      }
    >
      <p role="status" className="text-body">
        {notice}
      </p>
      {query.error && <Problem error={query.error} />}
      {query.isPending ? (
        <Loading what="Störungsfall" />
      ) : (
        item && (
          <>
            <Card title={stateLabel(item)} aside={`Stand ${item.revision}`}>
              <p>
                Gemeldet am {date(item.reported_on)} ·{" "}
                {item.repaired_on ? `Behoben am ${date(item.repaired_on)}` : "Entstörung läuft"}
              </p>
              <p className="break-all text-body">
                Konto{" "}
                <Link
                  to="/konten/$account"
                  params={{ account: item.account }}
                  className="text-accent underline"
                >
                  {item.account}
                </Link>{" "}
                · Anschluss {item.subscription}
              </p>
              {item.claim && (
                <p className="mt-2 break-all">
                  Antrag eingegangen am {date(item.claim.received_on)} · Beleg {item.claim.id}
                </p>
              )}
              {item.owner && <p>Zuständig: {item.owner}</p>}
              {item.reason && <p className="break-words">{item.reason}</p>}
              {item.reviewed_by && (
                <p>
                  Geprüft durch {item.reviewed_by} am {date(item.reviewed_on)}
                </p>
              )}
              <div className="mt-3">
                <Button onPress={() => void query.refetch()} isDisabled={query.isFetching}>
                  Stand aktualisieren
                </Button>
              </div>
            </Card>
            <ClaimForm key={id} id={id} hasClaim={Boolean(item.claim)} />
            {item.estimate_cents != null && (
              <Card title="Laufende Schätzung">
                <p className="text-title1 font-semibold">{money(item.estimate_cents)}</p>
                {item.through && <p>Bewertung bis einschließlich {date(item.through)}</p>}
              </Card>
            )}
            {item.assessment_cents != null && (
              <Card title="Berechnete Entschädigung">
                <p className="text-title1 font-semibold">{money(item.assessment_cents)}</p>
                {item.through && <p>Bewertung bis einschließlich {date(item.through)}</p>}
                {item.breakdown?.gross_cents != null && item.breakdown.reduction_applied_cents != null && (
                  <>
                    <p>
                      Tag 3 und 4: {item.breakdown.first_band_days} Tage · Ab Tag 5:{" "}
                      {item.breakdown.later_band_days} Tage
                    </p>
                    <p>
                      {money(item.breakdown.gross_cents)} vor Minderung ·{" "}
                      {money(item.breakdown.reduction_applied_cents)} angerechnet
                    </p>
                  </>
                )}
                {item.rule && <p className="text-body text-text-2">{item.rule}</p>}
                {item.state === "proposed" && item.claim && (
                  <div className="mt-3">
                    <Button
                      variant="primary"
                      onPress={() => approve.mutate(item.revision)}
                      isDisabled={approve.isPending}
                    >
                      Gutschrift über {money(item.assessment_cents)} freigeben
                    </Button>
                  </div>
                )}
                {approve.error && <Problem error={approve.error} />}
              </Card>
            )}
            {item.correction_required && (
              <Card title="Korrektur prüfen" tone="info">
                Nach der Freigabe sind weitere Nachweise eingegangen. Die ursprüngliche Gutschrift bleibt
                belegt.
              </Card>
            )}
            {item.external_resolution && (
              <Card title={item.external_settled ? "Extern ausgeglichen" : "Externe Teilzahlung"}>
                {item.external_resolution?.cents != null && (
                  <p>{money(item.external_resolution.cents)} bereits gezahlt.</p>
                )}
                <p className="break-all">Abrechnungsbeleg {item.external_resolution?.reference}</p>
                <p>
                  Geprüft durch {item.external_resolution?.reviewed_by} am{" "}
                  {date(item.external_resolution?.reviewed_on)}
                </p>
              </Card>
            )}
            {item.approved_cents != null && (
              <Card title="Gutschrift">
                <p>
                  {money(item.approved_cents)} freigegeben durch {item.approved_by} am{" "}
                  {date(item.approved_on)}
                </p>
                {item.frozen_review?.evidence && (
                  <details className="my-3">
                    <summary>Nachweis der Freigabe</summary>
                    <p>
                      Prüfstand {item.frozen_review.revision} · Geprüft durch {item.frozen_review.reviewed_by}{" "}
                      am {date(item.frozen_review.reviewed_on)}
                    </p>
                    {item.frozen_review.evidence.monthly_fee_cents != null && (
                      <p>
                        Monatliches Entgelt {money(item.frozen_review.evidence.monthly_fee_cents)} ·{" "}
                        {item.frozen_review.evidence.fee_reference}
                      </p>
                    )}
                    <p className="break-words">
                      Störungsnachweis {item.frozen_review.evidence.evidence_reference}
                    </p>
                    <p className="break-words">{item.frozen_review.evidence.reason}</p>
                  </details>
                )}
                {item.booked_cents != null && item.reference ? (
                  <p>
                    {money(item.booked_cents)} an das Kontosystem übergeben · {item.reference}
                  </p>
                ) : (
                  <p>
                    {item.booking_status === "unavailable"
                      ? "Der Stand im Kontosystem ist derzeit nicht abrufbar."
                      : "Das Kontosystem hat die Gutschrift noch nicht angenommen."}
                  </p>
                )}
              </Card>
            )}
            {item.claim && (item.approved_cents == null || item.correction_required) && (
              <ReviewForm
                key={`${id}/${item.revision}`}
                id={id}
                revision={item.revision}
                observations={item.observations ?? []}
                review={item.review}
                update={() => update("Prüfung gespeichert.")}
              />
            )}
          </>
        )
      )}
    </Page>
  );
}
