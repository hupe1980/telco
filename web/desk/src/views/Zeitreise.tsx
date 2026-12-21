import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { billd, chargingd, contractd, ok, usaged } from "../api/client";
import type { Clock } from "../api/types";
import { date, nextMonth, plusDay } from "../lib/format";
import { Badge, Button, Card, Loading, Page, Problem, Status } from "../ui/bits";

type ContractdMoved = Clock & {
  passes: { notices: number; renewed: number; ended: number; skipped: boolean };
  delivered: number;
  behind: number;
};
type BilldMoved = Clock & {
  passes: {
    sealed: number;
    held: number;
    handed_over: number;
    refused: number;
    skipped: boolean;
  };
};
type Step = { to: string; contractd: ContractdMoved; billd: BilldMoved };

const SAID: [keyof ContractdMoved["passes"] | keyof BilldMoved["passes"], string][] = [
  ["notices", "Verlängerungshinweise"],
  ["renewed", "verlängert"],
  ["ended", "beendet"],
  ["sealed", "Monate abgerechnet"],
  ["held", "Monate angehalten"],
  ["handed_over", "Übergaben angenommen"],
  ["refused", "Übergaben abgelehnt"],
];

/** contractd first: it delivers the day's facts to billd before it answers; then billd bills them. */
export async function travel(to: string): Promise<Step> {
  const c = await ok<ContractdMoved>("contractd", contractd.PUT("/clock", { body: { today: to } }));
  await ok<Clock>("chargingd", chargingd.PUT("/clock", { body: { today: to } }));
  const b = await ok<BilldMoved>("billd", billd.PUT("/clock", { body: { today: to } }));
  await ok<Clock>("usaged", usaged.PUT("/clock", { body: { today: to } }));
  return { to, contractd: c, billd: b };
}

export function Zeitreise() {
  const qc = useQueryClient();
  const [log, setLog] = useState<Step[]>([]);
  const [pick, setPick] = useState("");
  const clocks = useQuery({
    queryKey: ["clock", "estate"],
    retry: false,
    queryFn: async () => {
      const [c, b, online, usage] = await Promise.allSettled([
        ok<Clock>("contractd", contractd.GET("/clock")),
        ok<Clock>("billd", billd.GET("/clock")),
        ok<Clock>("chargingd", chargingd.GET("/clock")),
        ok<Clock>("usaged", usaged.GET("/clock")),
      ]);
      return {
        usaged: usage.status === "fulfilled" ? usage.value : null,
        chargingd: online.status === "fulfilled" ? online.value : null,
        contractd: c.status === "fulfilled" ? c.value : null,
        billd: b.status === "fulfilled" ? b.value : null,
      };
    },
  });
  const move = useMutation({
    mutationFn: travel,
    onSuccess: (step) => {
      setLog((l) => [step, ...l].slice(0, 24));
      void qc.invalidateQueries();
    },
  });
  if (clocks.isPending)
    return (
      <Page title="Zeitreise">
        <Loading what="Die Uhr" />
      </Page>
    );
  const c = clocks.data?.contractd;
  const b = clocks.data?.billd;
  const today = c?.today;
  const online = clocks.data?.chargingd;
  const usage = clocks.data?.usaged;
  if (!c || !b || !online || !usage) {
    return (
      <Page title="Zeitreise">
        <Card>
          <p>
            Die Zeitreise benötigt vier erreichbare Testuhren. Derzeit fehlt die Bestätigung von{" "}
            {[!c && "contractd", !b && "billd", !online && "chargingd", !usage && "usaged"]
              .filter(Boolean)
              .join(", ")}
            .
          </p>
          <p className="mt-2 text-body text-text-2">
            Für eine Zeitreise alle vier Dienste mit <code>TELCO_CLOCK=test:2026-10-01</code> starten.
          </p>
        </Card>
      </Page>
    );
  }
  const apart = c.today !== b.today || c.today !== online.today || c.today !== usage.today;
  return (
    <Page title="Zeitreise" lead="Testdatum für Verträge, Nutzung und Abrechnung.">
      <Card>
        <div className="flex flex-wrap items-end justify-between gap-4">
          <div>
            <p className="text-body text-text-2">Heute ist</p>
            <p className="text-large-title font-semibold tabular-nums">{date(today)}</p>
            {apart && (
              <Status tone="critical">
                Gesprächsimporte: {date(usage.today)} · Online-Abrechnung: {date(online.today)} · Abrechnung:{" "}
                {date(b.today)}. Der nächste Schritt gleicht die Uhren ab.
              </Status>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              isDisabled={move.isPending || !today}
              onPress={() => today && move.mutate(plusDay(today))}
            >
              +1 Tag
            </Button>
            <Button
              variant="primary"
              isDisabled={move.isPending || !today}
              onPress={() => today && move.mutate(nextMonth(today))}
            >
              +1 Monat
            </Button>
            <form
              className="flex items-center gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                if (pick) move.mutate(pick);
              }}
            >
              <label className="sr-only" htmlFor="zeit-pick">
                Datum
              </label>
              <input
                id="zeit-pick"
                type="date"
                value={pick}
                min={today}
                onChange={(e) => setPick(e.target.value)}
                className="rounded-control border border-control-edge bg-surface-raised px-3 py-1 text-body"
              />
              <Button type="submit" isDisabled={move.isPending || !pick}>
                Springen
              </Button>
            </form>
          </div>
        </div>
      </Card>
      {move.isPending && <Loading what="Der Tag" />}
      {move.isError && <Problem error={move.error} />}
      {log.length > 0 && (
        <Card title="Was geschah">
          <ol className="grid gap-3">
            {log.map((s) => {
              const passes: Record<string, number | boolean> = { ...s.contractd.passes, ...s.billd.passes };
              const said = SAID.filter(([k]) => Number(passes[k]) > 0);
              return (
                <li
                  key={`${s.to}-${s.contractd.delivered}-${said.length}`}
                  className="flex flex-wrap items-baseline gap-2 border-t border-separator pt-3 first:border-0 first:pt-0"
                >
                  <b className="w-28 tabular-nums">{date(s.to)}</b>
                  {said.length === 0 && <span className="text-body text-text-2">nichts fällig</span>}
                  {said.map(([k, label]) => (
                    <Badge key={k} tone={k === "refused" ? "critical" : k === "held" ? "info" : undefined}>
                      {String(passes[k])} {label}
                    </Badge>
                  ))}
                  {s.contractd.delivered > 0 && (
                    <span className="text-callout text-text-2">
                      {s.contractd.delivered} Ereignisse an billd
                    </span>
                  )}
                  {s.contractd.behind > 0 && (
                    <Badge tone="critical">{s.contractd.behind} Zustellungen hängen</Badge>
                  )}
                </li>
              );
            })}
          </ol>
        </Card>
      )}
    </Page>
  );
}
