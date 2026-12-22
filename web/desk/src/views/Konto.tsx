import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import { useState } from "react";
import { billd, contractd, ok } from "../api/client";
import type {
  Account,
  Bill,
  ContractView,
  Customer,
  Feed,
  Hold,
  Status as ServiceStatus,
} from "../api/types";
import { date, eur, eventLabel, month } from "../lib/format";
import { Badge, Button, Card, Empty, Field, Loading, Page, Problem, Sheet, Status } from "../ui/bits";
import { EmailDialog, EraseDialog } from "../ui/dialogs";

import { Guthaben } from "./Guthaben";

const KIND: Record<Bill["kind"], string> = {
  invoice: "Abrechnung",
  final: "Schlussabrechnung",
};

function days(from: string, to: string): number {
  return (Date.parse(to) - Date.parse(from)) / 86_400_000;
}

/** A contract as a line: start, the last day to cancel, the end of the minimum term, today. */
function ContractLine({ c, today }: { c: ContractView; today: string | undefined }) {
  const end = c.initial_term_end;
  const span = end ? Math.max(days(c.start_on, end), 1) : 1;
  const at = (d: string) => `${Math.min(100, Math.max(0, (days(c.start_on, d) / span) * 100)).toFixed(1)}%`;
  const label = `Vertrag seit ${date(c.start_on)}${end ? `, Mindestlaufzeit bis ${date(end)}` : ""}${c.last_day_to_cancel ? `, kündigen bis ${date(c.last_day_to_cancel)}` : ""}`;
  return (
    <div>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="font-semibold">
          {c.consumer ? "Verbrauchervertrag" : "Geschäftsvertrag"} · {c.initial_months} Monate
        </p>
        <Badge tone={c.state === "effective" ? "done" : c.state === "awaiting_approval" ? "info" : undefined}>
          {{
            effective: "wirksam",
            awaiting_approval: "wartet auf Bestätigung",
            ended: "beendet",
            voided: "hinfällig",
          }[c.state] ?? c.state}
        </Badge>
      </div>
      {end && (
        <div role="img" aria-label={label} className="mt-3">
          <div aria-hidden="true" className="relative h-2 rounded-full bg-fill-strong">
            {today && (
              <span
                className="absolute inset-y-0 left-0 rounded-full bg-accent"
                style={{ width: at(today) }}
              />
            )}
            {c.last_day_to_cancel && (
              <i
                className="absolute -top-1 h-4 w-0.5 rounded bg-accent"
                style={{ left: at(c.last_day_to_cancel) }}
              />
            )}
          </div>
          <div aria-hidden="true" className="mt-2 grid grid-cols-3 gap-1 text-callout text-text-2">
            <span>
              <b className="block text-body text-text">{date(c.start_on)}</b>Beginn
            </span>
            <span className="text-center">
              {c.last_day_to_cancel && (
                <>
                  <b className="block text-body text-accent">{date(c.last_day_to_cancel)}</b>
                  Kündigen bis
                </>
              )}
            </span>
            <span className="text-right">
              <b className="block text-body text-text">{date(end)}</b>Mindestlaufzeit
            </span>
          </div>
        </div>
      )}
      {c.subscriptions.map((sub) => (
        <div key={sub.id} className="mt-2 flex flex-wrap items-baseline gap-x-4 gap-y-1">
          <Link
            className="text-body text-accent underline"
            to="/anschluesse/$subscription/nutzung"
            params={{ subscription: sub.id }}
          >
            Nutzung für {sub.product}
            {c.subscriptions.length > 1 && (
              <span className="num text-callout text-text-2"> ({sub.id.slice(-6)})</span>
            )}
          </Link>
          {c.consumer && (
            <Link
              className="text-body text-accent underline"
              to="/terminfaelle/neu"
              search={{ anschluss: sub.id }}
            >
              Terminfall eröffnen
            </Link>
          )}
        </div>
      ))}
      {c.termination_effective_on && (
        <Status tone="info">Gekündigt zum {date(c.termination_effective_on)}</Status>
      )}
    </div>
  );
}

function MoveDialog({ customer, today, onDone }: { customer: Customer; today: string; onDone: () => void }) {
  const [open, setOpen] = useState(false);
  const [street, setStreet] = useState("");
  const [postcode, setPostcode] = useState("");
  const [city, setCity] = useState(customer.city ?? "");
  const move = useMutation({
    mutationFn: () =>
      ok(
        "contractd",
        contractd.POST("/customers/{id}/address", {
          params: { path: { id: customer.id } },
          body: { street, postcode, city, from: today },
        }),
      ),
    onSuccess: () => {
      setOpen(false);
      onDone();
    },
  });
  return (
    <>
      <Button onPress={() => setOpen(true)}>Umzug erfassen</Button>
      <Sheet isOpen={open} onOpenChange={setOpen} title="Umzug erfassen">
        <p className="text-body text-text-2">
          Gilt ab {date(today)}. Das Kontosystem erfährt die neue Anschrift von selbst.
        </p>
        <Field label="Straße und Hausnummer" value={street} onChange={setStreet} autoFocus />
        <div className="grid grid-cols-[8rem_1fr] gap-3">
          <Field label="PLZ" value={postcode} onChange={setPostcode} />
          <Field label="Ort" value={city} onChange={setCity} />
        </div>
        {move.isError && <Problem error={move.error} />}
        <div className="flex justify-end gap-2">
          <Button onPress={() => setOpen(false)}>Abbrechen</Button>
          <Button
            variant="primary"
            isDisabled={!street || !postcode || !city || move.isPending}
            onPress={() => move.mutate()}
          >
            Umzug speichern
          </Button>
        </div>
      </Sheet>
    </>
  );
}

export function Konto() {
  const [all, setAll] = useState(false);
  const { account: id } = useParams({ from: "/konten/$account" });
  const qc = useQueryClient();
  const refresh = () => void qc.invalidateQueries();
  const account = useQuery({
    queryKey: ["account", id],
    queryFn: () =>
      ok<Account>("contractd", contractd.GET("/billing-accounts/{id}", { params: { path: { id } } })),
  });
  const customerId = account.data?.customer_id;
  const customer = useQuery({
    queryKey: ["customer", customerId],
    queryFn: () =>
      ok<Customer>(
        "contractd",
        contractd.GET("/customers/{id}", { params: { path: { id: customerId ?? "" } } }),
      ),
    enabled: Boolean(customerId),
  });
  const contracts = useQuery({
    queryKey: ["contracts", id],
    queryFn: () =>
      ok<ContractView[]>(
        "contractd",
        contractd.GET("/billing-accounts/{id}/contracts", { params: { path: { id } } }),
      ),
  });
  const bills = useQuery({
    queryKey: ["bills", id],
    queryFn: () =>
      ok<Bill[]>("billd", billd.GET("/billing-accounts/{id}/bills", { params: { path: { id } } })),
  });
  const holds = useQuery({
    queryKey: ["holds", id],
    queryFn: () =>
      ok<Hold[]>("billd", billd.GET("/billing-accounts/{id}/holds", { params: { path: { id } } })),
  });
  const clock = useQuery({
    queryKey: ["status", "contractd"],
    queryFn: () => ok<ServiceStatus>("contractd", contractd.GET("/status")),
    retry: false,
  });
  const today = clock.isSuccess ? clock.data.today : "";
  const subjects = [
    `billing-account/${id}`,
    ...(customerId ? [`customer/${customerId}`] : []),
    ...(contracts.data ?? []).flatMap((c) => [
      `contract/${c.id}`,
      // product-lifecycle@1 names the contract by its bare id.
      c.id,
      ...c.subscriptions.map((s) => `subscription/${s.id}`),
    ]),
    ...(bills.data ?? []).map((b) => `bill/${b.id}`),
  ];
  const timeline = useQuery({
    queryKey: ["timeline", subjects],
    enabled: contracts.isSuccess && bills.isSuccess,
    queryFn: async () => {
      const query = { subjects: subjects.slice(0, 50).join(","), limit: 500 };
      const [a, b] = await Promise.all([
        ok<Feed>("contractd", contractd.GET("/events", { params: { query } })),
        ok<Feed>("billd", billd.GET("/events", { params: { query } })),
      ]);
      return {
        events: [...a.events, ...b.events].sort(
          (x, y) => y.time.localeCompare(x.time) || x.id.localeCompare(y.id),
        ),
        fullPage: a.events.length === 500 || b.events.length === 500,
      };
    },
  });
  if (account.isError)
    return (
      <Page title="Konto">
        <Problem error={account.error} />
      </Page>
    );
  if (!account.data)
    return (
      <Page title="Konto">
        <Loading what="Das Konto" />
      </Page>
    );
  const a = account.data;
  const c = customer.data;
  return (
    <Page
      title={c?.erased_on ? "Gelöschter Kunde" : (c?.name ?? "Konto")}
      lead={
        <span>
          <span className="num">{a.number}</span> ·{" "}
          {!c
            ? "…"
            : c.erased_on
              ? `Gelöscht am ${date(c.erased_on)}`
              : `${c.street}, ${c.postcode} ${c.city}`}
        </span>
      }
      actions={
        <div className="flex flex-wrap gap-2">
          {clock.isError && <Problem error={clock.error} />}
          {c && !c.erased_on && today && <MoveDialog customer={c} today={today} onDone={refresh} />}
          {!c?.erased_on && <EmailDialog account={a.id} current={a.invoice_email} onDone={refresh} />}
          {c && !c.erased_on && <EraseDialog customer={c.id} onDone={refresh} />}
        </div>
      }
    >
      {(holds.data ?? []).length > 0 && (
        <Card tone="info" title="Ein Monat wartet">
          {(holds.data ?? []).map((h) => (
            <p key={h.period} className="text-body">
              {month(h.period)}:{" "}
              {h.fix ? (
                <>
                  setzen Sie <code>{h.fix.field}</code> — {h.fix.operation}
                </>
              ) : (
                h.code
              )}
            </p>
          ))}
        </Card>
      )}
      <div className="grid gap-4 md:grid-cols-2">
        <Card title="Rechnungsversand">
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-body">
            <dt className="text-text-2">Rechnungs-E-Mail</dt>
            <dd className="break-all">
              {a.invoice_email ?? "— (Post)"}
              {a.invoice_email_since && (
                <span className="block text-text-2">zugestimmt am {date(a.invoice_email_since)}</span>
              )}
            </dd>
            {a.vat_id && (
              <>
                <dt className="text-text-2">USt-IdNr.</dt>
                <dd className="num">{a.vat_id}</dd>
              </>
            )}
            {a.buyer_reference && (
              <>
                <dt className="text-text-2">Leitweg-ID</dt>
                <dd className="num break-all">{a.buyer_reference}</dd>
              </>
            )}
          </dl>
          <p className="measure mt-3 text-body text-text-2">
            Rechnungen, Zahlungen, Lastschriftmandate und Mahnungen führt das Kontosystem.
          </p>
        </Card>
        <Card title="Verträge">
          {contracts.isError && <Problem error={contracts.error} />}
          {contracts.data?.length === 0 && <Empty>Kein Vertrag.</Empty>}
          <div className="grid gap-5">
            {(contracts.data ?? []).map((k) => (
              <ContractLine key={k.id} c={k} today={today} />
            ))}
          </div>
        </Card>
      </div>
      <Guthaben
        key={a.id}
        account={a.id}
        subscriptions={(contracts.data ?? []).flatMap((c) => c.subscriptions)}
      />
      <Card title="Abgerechnete Monate" aside={bills.data && `${bills.data.length}`}>
        {bills.isError && <Problem error={bills.error} />}
        {bills.data?.length === 0 && <Empty>Noch kein Monat abgerechnet.</Empty>}
        {bills.data && bills.data.length > 0 && (
          <table className="w-full text-body">
            <caption className="sr-only">Abgerechnete Monate des Kontos</caption>
            <thead className="text-left text-callout text-text-2">
              <tr>
                <th scope="col" className="py-1 font-normal">
                  Nummer
                </th>
                <th scope="col" className="py-1 font-normal">
                  Monat
                </th>
                <th scope="col" className="hidden py-1 font-normal sm:table-cell">
                  Art
                </th>
                <th scope="col" className="py-1 text-right font-normal">
                  Betrag
                </th>
              </tr>
            </thead>
            <tbody>
              {[...bills.data].reverse().map((b) => (
                <tr key={b.id} className="border-t border-separator">
                  <td className="py-2">
                    <Link
                      to="/abrechnungen/$bill"
                      params={{ bill: b.id }}
                      className="num whitespace-nowrap text-accent hover:underline"
                    >
                      {b.number}
                    </Link>
                  </td>
                  <td className="py-2">{month(b.period)}</td>
                  <td className="hidden py-2 sm:table-cell">
                    <Badge>{KIND[b.kind]}</Badge>
                  </td>
                  <td className="py-2 text-right">{eur(b.gross)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Card>
      <Card title="Verlauf" aside="Verträge und Abrechnung">
        {timeline.isError && <Problem error={timeline.error} />}
        {bills.isError || contracts.isError ? (
          <p>Der Verlauf wartet auf Verträge und Abrechnungen.</p>
        ) : (
          timeline.isPending && <Loading what="Der Verlauf" />
        )}
        {timeline.data && (subjects.length > 50 || timeline.data.fullPage) && (
          <p className="mb-3 text-body text-text-2">
            Ausschnitt des Verlaufs. Berücksichtigt sind {Math.min(subjects.length, 50)} von {subjects.length}{" "}
            Bezugsobjekten und bis zu 500 Ereignisse je Dienst.
          </p>
        )}
        <ol className="relative grid gap-3 border-l border-separator pl-4">
          {(all ? (timeline.data?.events ?? []) : (timeline.data?.events ?? []).slice(0, 8)).map((e) => (
            <li key={e.id} className="relative">
              <span
                aria-hidden="true"
                className={`absolute top-1.5 -left-[21px] size-2.5 rounded-full ${e.source.endsWith("billd") ? "bg-chart-3" : "bg-accent"}`}
              />
              <p className="text-body">
                <b>{eventLabel(e.type)}</b> <span className="text-text-2">· {date(e.businessdate)}</span>
              </p>
              <p className="text-callout text-text-2">
                {e.source.endsWith("billd") ? "Abrechnung" : "Verträge"}
              </p>
            </li>
          ))}
        </ol>
        {!all && (timeline.data?.events.length ?? 0) > 8 && (
          <Button className="mt-3" onPress={() => setAll(true)}>
            {timeline.data?.events.length} geladene Ereignisse zeigen
          </Button>
        )}
      </Card>
    </Page>
  );
}
