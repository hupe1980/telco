import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { components } from "../api/chargingd.gen";
import { ApiError, billd, chargingd, ok } from "../api/client";
import { eur } from "../lib/format";
import { Button, Card, Field, Loading, Problem, Status } from "../ui/bits";

import { GuthabenKorrektur } from "./GuthabenKorrektur";

type Wallet = components["schemas"]["PrepaidWallet"];

function parseCents(input: string) {
  if (!/^\d{1,9}([,.]\d{1,2})?$/.test(input.trim())) return null;
  const [whole, fraction = ""] = input.trim().split(/[,.]/);
  return Number(whole) * 100 + Number(fraction.padEnd(2, "0"));
}

function Enrollment({
  account,
  subscriptions,
  refresh,
  accepted,
}: {
  account: string;
  accepted: () => void;
  subscriptions: { id: string; product: string }[];
  refresh: () => Promise<void>;
}) {
  const [selected, setSelected] = useState<string[]>([]);
  const [limit, setLimit] = useState("");
  const cents = parseCents(limit);
  const enroll = useMutation({
    mutationFn: () =>
      ok(
        "billd",
        billd.POST("/prepaid/enrollments", {
          body: { account, subscriptions: selected, cap_cents: cents ?? 0 },
        }),
      ),
    onSuccess: async () => {
      accepted();
      await refresh();
    },
  });
  return (
    <details>
      <summary className="cursor-pointer text-accent">Prepaid einrichten</summary>
      <div className="mt-3 grid gap-3">
        <fieldset>
          <legend>Abzurechnende Anschlüsse</legend>
          {subscriptions.map((s) => (
            <label key={s.id} className="block break-all">
              <input
                type="checkbox"
                checked={selected.includes(s.id)}
                onChange={(e) =>
                  setSelected(e.target.checked ? [...selected, s.id] : selected.filter((id) => id !== s.id))
                }
              />{" "}
              {s.product} · {s.id}
            </label>
          ))}
        </fieldset>
        <Field label="Monatslimit in Euro" value={limit} onChange={setLimit} />
        <Button
          isDisabled={cents === null || !selected.length || enroll.isPending}
          onPress={() => enroll.mutate()}
        >
          Prepaid aktivieren
        </Button>
        {enroll.isSuccess && <p role="status">Einrichtung angenommen. Das Konto wird bereitgestellt.</p>}
        {enroll.error && <Problem error={enroll.error} />}
      </div>
    </details>
  );
}

/** A payment the account system does not report by itself, added once however often it is sent. */
function TopUp({ wallet, refresh }: { wallet: Wallet; refresh: () => Promise<void> }) {
  const [payment, setPayment] = useState("");
  const [amount, setAmount] = useState("");
  const [day, setDay] = useState(wallet.business_date);
  const cents = parseCents(amount);
  const fund = useMutation({
    mutationFn: () =>
      ok(
        "chargingd",
        chargingd.POST("/prepaid/top-ups", {
          body: { account: wallet.account, payment: payment.trim(), amount_cents: cents ?? 0, date: day },
        }),
      ),
    onSuccess: async () => {
      setPayment("");
      setAmount("");
      await refresh();
    },
  });
  const edit = (setter: (s: string) => void) => (value: string) => {
    setter(value);
    fund.reset();
  };
  return (
    <details>
      <summary className="cursor-pointer text-accent">Aufladung erfassen</summary>
      <div className="mt-3 grid gap-3">
        <p className="measure text-body">
          Nur für Zahlungen, die nicht von selbst erscheinen, etwa weil der Verwendungszweck fehlte.
        </p>
        <Field label="Zahlung (Kennung im Kontosystem)" value={payment} onChange={edit(setPayment)} />
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Betrag in Euro" value={amount} onChange={edit(setAmount)} />
          <Field label="Eingegangen am" type="date" value={day} onChange={edit(setDay)} />
        </div>
        <Button
          isDisabled={!payment.trim() || !cents || !day || fund.isPending}
          onPress={() => fund.mutate()}
        >
          {cents ? `${eur(cents / 100)} aufladen` : "Aufladen"}
        </Button>
        {fund.error && <Problem error={fund.error} />}
        {fund.isSuccess && <p role="status">Aufladung erfasst.</p>}
      </div>
    </details>
  );
}

function ChangeLimit({
  account,
  date,
  refresh,
}: {
  account: string;
  date: string;
  refresh: () => Promise<void>;
}) {
  const [amount, setAmount] = useState("");
  const [reason, setReason] = useState("");
  const [id, setId] = useState(() => crypto.randomUUID());
  const cents = parseCents(amount);
  const change = useMutation({
    mutationFn: () =>
      ok(
        "chargingd",
        chargingd.POST("/prepaid/caps", {
          body: { id, account, date, cap_cents: cents ?? 0, reason: reason.trim() },
        }),
      ),
    onSuccess: async () => {
      setAmount("");
      setReason("");
      setId(crypto.randomUUID());
      await refresh();
    },
  });
  const edit = (setter: (s: string) => void, value: string) => {
    setter(value);
    setId(crypto.randomUUID());
    change.reset();
  };
  return (
    <details>
      <summary className="cursor-pointer text-accent">Monatslimit ändern</summary>
      <div className="mt-3 grid gap-3">
        <Field label="Neues Monatslimit in Euro" value={amount} onChange={(v) => edit(setAmount, v)} />
        <Field label="Grund der Änderung" value={reason} onChange={(v) => edit(setReason, v)} />
        <Button
          isDisabled={!date || cents === null || !reason.trim() || change.isPending}
          onPress={() => change.mutate()}
        >
          Limit speichern
        </Button>
        {change.error && <Problem error={change.error} />}
        {change.isSuccess && <p role="status">Monatslimit gespeichert.</p>}
      </div>
    </details>
  );
}

export function Guthaben({
  account,
  subscriptions,
}: {
  account: string;
  subscriptions: { id: string; product: string }[];
}) {
  const cache = useQueryClient();
  const [provisioning, setProvisioning] = useState(false);
  const key = ["prepaid-wallet", account];
  const refresh = async () => {
    await cache.invalidateQueries({ queryKey: key });
  };
  const wallet = useQuery({
    queryKey: key,
    retry: false,
    refetchInterval: (query) => (provisioning && !query.state.data ? 3000 : false),
    queryFn: () =>
      ok<Wallet>("chargingd", chargingd.GET("/prepaid/wallets/{id}", { params: { path: { id: account } } })),
  });
  const w = wallet.data;
  return (
    <Card title="Prepaid-Guthaben">
      {wallet.error instanceof ApiError && wallet.error.code === "prepaid.not-found" ? (
        <Enrollment
          account={account}
          subscriptions={subscriptions}
          refresh={refresh}
          accepted={() => setProvisioning(true)}
        />
      ) : wallet.error ? (
        <Problem error={wallet.error} />
      ) : !w ? (
        <Loading what="Das Guthaben" />
      ) : (
        <div className="grid gap-3">
          <div>
            <strong className="text-title1 tabular-nums">{eur(w.available_cents / 100)}</strong> verfügbar
          </div>
          <p className="measure">
            Aufladen per Überweisung mit dem Verwendungszweck <strong className="num">{w.rf}</strong>. Das
            Guthaben steigt von selbst, sobald das Kontosystem das Geld gebucht hat.
          </p>
          <p>
            Monatsverbrauch {eur(w.spent_cents / 100)} von {eur(w.cap_cents / 100)}.
          </p>
          {w.reserved_cents > 0 && (
            <p>
              Gebuchtes Guthaben {eur(w.balance_cents / 100)} · Für Online-Nutzung reserviert{" "}
              {eur(w.reserved_cents / 100)}
            </p>
          )}
          {w.shortfall_cents > 0 && (
            <Status tone="critical">Rückbuchung in Klärung · {eur(w.shortfall_cents / 100)}</Status>
          )}
          {w.restriction && (
            <p>
              Netzauftrag · {w.restriction.action === "restrict" ? "Einschränkung" : "Freigabe"} ·{" "}
              {w.restriction.status === "confirmed"
                ? "bestätigt"
                : w.restriction.status === "failed"
                  ? "fehlgeschlagen"
                  : "Bestätigung ausstehend"}
            </p>
          )}
          <a className="text-accent underline" href={`/api/chargingd/prepaid/wallets/${account}/html`}>
            Guthabenauszug ansehen
          </a>
          {w.movements.length > 0 && (
            <details>
              <summary className="cursor-pointer text-accent">Bewegungen</summary>
              <ol className="divide-y divide-separator">
                {w.movements.map((row) => (
                  <li
                    key={`${row.recorded_at}/${row.kind}/${row.input?.payment ?? row.rating_evidence ?? ""}`}
                    className="grid gap-1 py-2 text-body"
                  >
                    <strong>
                      {
                        {
                          fund: "Aufladung",
                          reversal: "Rückbuchung",
                          charge: "Nutzung",
                          online: "Online-Abrechnung",
                          cap: "Limitänderung",
                          resolution: "Prüfung abgeschlossen",
                        }[row.kind]
                      }{" "}
                      · {eur(row.delta_cents / 100)}
                    </strong>
                    <span>
                      {row.date}
                      {row.input?.month && ` · Leistungsmonat ${row.input.month.slice(0, 7)}`}
                    </span>
                    {row.reason && <span>{row.reason}</span>}
                    {!!row.exposure_cents && (
                      <span>Vom Betreiber getragen: {eur(row.exposure_cents / 100)}</span>
                    )}
                    {row.input?.payment && <span className="break-all">Zahlung: {row.input.payment}</span>}
                    {row.rating_evidence && (
                      <a
                        className="text-accent underline"
                        href={`/api/billd/prepaid/ratings/${encodeURIComponent(row.rating_evidence)}`}
                      >
                        Bewertungsnachweis (JSON)
                      </a>
                    )}
                  </li>
                ))}
              </ol>
            </details>
          )}
          <TopUp wallet={w} refresh={refresh} />
          <GuthabenKorrektur wallet={w} refresh={refresh} />
          <ChangeLimit account={account} date={w.business_date} refresh={refresh} />
        </div>
      )}
    </Card>
  );
}
