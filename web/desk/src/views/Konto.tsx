import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import { useState } from "react";
import { billd, contractd, ok } from "../api/client";
import type { Account, Bill, ContractView, Customer, Feed, Hold, Status } from "../api/types";
import { date, eur, eventLabel, month } from "../lib/format";
import { Badge, Button, Card, Empty, Field, Loading, Page, Problem, Sheet } from "../ui/bits";
import { EmailDialog, EraseDialog } from "../ui/dialogs";

import { Guthaben } from "./Guthaben";

const KIND: Record<Bill["kind"], string> = {
  invoice: "Rechnung",
  final: "Schlussrechnung",
  "credit-note": "Storno",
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
        <p className="font-medium">
          {c.consumer ? "Verbrauchervertrag" : "Geschäftsvertrag"} · {c.initial_months} Monate
        </p>
        <Badge tone={c.state === "effective" ? "ok" : c.state === "ended" ? "muted" : "warn"}>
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
          <div aria-hidden="true" className="relative h-2 rounded-full bg-line">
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
          <div aria-hidden="true" className="mt-2 grid grid-cols-3 gap-1 text-xs text-muted">
            <span>
              <b className="block text-[13px] text-ink sm:text-sm">{date(c.start_on)}</b>Beginn
            </span>
            <span className="text-center">
              {c.last_day_to_cancel && (
                <>
                  <b className="block text-[13px] text-accent sm:text-sm">{date(c.last_day_to_cancel)}</b>
                  Kündigen bis
                </>
              )}
            </span>
            <span className="text-right">
              <b className="block text-[13px] text-ink sm:text-sm">{date(end)}</b>Mindestlaufzeit
            </span>
          </div>
        </div>
      )}
      {c.subscriptions.map((sub) => (
        <div key={sub.id} className="mt-2 flex flex-wrap items-baseline gap-x-4 gap-y-1">
          <Link
            className="break-all text-sm text-accent underline"
            to="/anschluesse/$subscription/nutzung"
            params={{ subscription: sub.id }}
          >
            Nutzung für {sub.product} <span className="font-mono text-xs text-muted">({sub.id})</span>
          </Link>
          {c.consumer && (
            <Link
              className="text-sm text-accent underline"
              to="/terminfaelle/neu"
              search={{ anschluss: sub.id }}
            >
              Terminfall eröffnen
            </Link>
          )}
        </div>
      ))}
      {c.termination_effective_on && (
        <p className="mt-2 text-sm text-warn">Gekündigt zum {date(c.termination_effective_on)}</p>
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
        <p className="text-sm text-muted">
          Gilt ab {date(today)}. Bereits erstellte Rechnungen behalten die alte Anschrift.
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
    queryFn: () => ok<Status>("contractd", contractd.GET("/status")),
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
      const q = { query: { subjects: subjects.slice(0, 50).join(","), limit: 500 } };
      const [a, b] = await Promise.all([
        ok<Feed>("contractd", contractd.GET("/events", { params: q })),
        ok<Feed>("billd", billd.GET("/events", { params: q })),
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
          <span className="font-mono">{a.number}</span> ·{" "}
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
        <Card tone="warn" title="Eine Rechnung wartet">
          {(holds.data ?? []).map((h) => (
            <p key={h.period} className="text-sm">
              {month(h.period)}:{" "}
              {h.fix ? (
                <>
                  setzen Sie <code className="font-mono">{h.fix.field}</code> — {h.fix.operation}
                </>
              ) : (
                h.code
              )}
            </p>
          ))}
        </Card>
      )}
      <div className="grid gap-4 md:grid-cols-2">
        <Card title="Zahlung">
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
            <dt className="text-muted">Weg</dt>
            <dd>{a.payment_method === "direct-debit" ? "Lastschrift" : "Überweisung"}</dd>
            {a.iban && (
              <>
                <dt className="text-muted">Konto</dt>
                <dd className="font-mono">{a.iban}</dd>
                <dt className="text-muted">Mandat</dt>
                <dd className="font-mono">{a.mandate_reference}</dd>
              </>
            )}
            <dt className="text-muted">Zahlungsziel</dt>
            <dd>{a.payment_terms_days} Tage</dd>
            <dt className="text-muted">Rechnungs-E-Mail</dt>
            <dd>{a.invoice_email ?? "—"}</dd>
            {a.vat_id && (
              <>
                <dt className="text-muted">USt-IdNr.</dt>
                <dd className="font-mono">{a.vat_id}</dd>
              </>
            )}
          </dl>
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
      <Card title="Rechnungen" aside={bills.data && `${bills.data.length}`}>
        {bills.isError && <Problem error={bills.error} />}
        {bills.data?.length === 0 && <Empty>Noch keine Rechnung.</Empty>}
        {bills.data && bills.data.length > 0 && (
          <table className="w-full text-sm">
            <caption className="sr-only">Rechnungen des Kontos</caption>
            <thead className="text-left text-xs text-muted">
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
                <tr key={b.id} className="border-t border-line">
                  <td className="py-2">
                    <Link
                      to="/rechnungen/$bill"
                      params={{ bill: b.id }}
                      className="font-mono whitespace-nowrap text-accent hover:underline"
                    >
                      {b.number}
                    </Link>
                  </td>
                  <td className="py-2">{month(b.period)}</td>
                  <td className="hidden py-2 sm:table-cell">
                    <Badge tone={b.kind === "credit-note" ? "warn" : "muted"}>{KIND[b.kind]}</Badge>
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
          <p>Der Verlauf wartet auf Verträge und Rechnungen.</p>
        ) : (
          timeline.isPending && <Loading what="Der Verlauf" />
        )}
        {timeline.data && (subjects.length > 50 || timeline.data.fullPage) && (
          <p className="mb-3 text-sm text-muted">
            Ausschnitt des Verlaufs. Berücksichtigt sind {Math.min(subjects.length, 50)} von {subjects.length}{" "}
            Bezugsobjekten und bis zu 500 Ereignisse je Dienst.
          </p>
        )}
        <ol className="relative grid gap-3 border-l border-line pl-4">
          {(all ? (timeline.data?.events ?? []) : (timeline.data?.events ?? []).slice(0, 8)).map((e) => (
            <li key={e.id} className="relative">
              <span
                aria-hidden="true"
                className={`absolute top-1.5 -left-[21px] size-2.5 rounded-full ${e.source.endsWith("billd") ? "bg-warn" : "bg-accent"}`}
              />
              <p className="text-sm">
                <b>{eventLabel(e.type)}</b> <span className="text-muted">· {date(e.businessdate)}</span>
              </p>
              <p className="font-mono text-xs text-muted">{e.type}</p>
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
