import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import type { components } from "../api/chargingd.gen";
import { chargingd, ok } from "../api/client";
import { date, eur } from "../lib/format";
import { Button, Field, Problem } from "../ui/bits";

type Wallet = components["schemas"]["PrepaidWallet"];

export function GuthabenKorrektur({ wallet, refresh }: { wallet: Wallet; refresh: () => Promise<void> }) {
  const [payment, setPayment] = useState("");
  const [reason, setReason] = useState("");
  const [resolution, setResolution] = useState("");
  const base = { account: wallet.account, date: wallet.business_date };
  const reverse = useMutation({
    mutationFn: () =>
      ok(
        "chargingd",
        chargingd.POST("/prepaid/reversals", {
          body: { ...base, payment: payment.trim(), reason: reason.trim() },
        }),
      ),
    onSuccess: async () => {
      setPayment("");
      setReason("");
      await refresh();
    },
  });
  const close = useMutation({
    mutationFn: () =>
      ok(
        "chargingd",
        chargingd.POST("/prepaid/shortfall-resolutions", {
          body: {
            ...base,
            id: wallet.shortfall_review ?? "",
            shortfall_cents: wallet.shortfall_cents,
            reason: resolution.trim(),
          },
        }),
      ),
    onSuccess: async () => {
      setResolution("");
      await refresh();
    },
  });
  return (
    <>
      <details>
        <summary className="cursor-pointer text-accent">Aufladung zurückbuchen</summary>
        <div className="mt-3 grid gap-3">
          <p>
            Eine Rückgabe im Kontosystem bucht telco selbst zurück. Hier nur für eine von Hand erfasste
            Aufladung, die zurückgegeben wurde. Sie wird vollständig vom Guthaben abgezogen. Reicht das
            Guthaben nicht aus, schlägt der Dienst eine Einschränkung vor.
          </p>
          <Field
            label="Zahlung der ursprünglichen Aufladung"
            value={payment}
            onChange={(v) => {
              setPayment(v);
              reverse.reset();
            }}
          />
          <Field
            label="Grund der Rückbuchung (steht im Guthabenauszug des Kunden)"
            value={reason}
            onChange={(v) => {
              setReason(v);
              reverse.reset();
            }}
          />
          <Button
            isDisabled={!payment.trim() || !reason.trim() || reverse.isPending}
            onPress={() => reverse.mutate()}
          >
            Aufladung vollständig zurückbuchen
          </Button>
          {reverse.error && <Problem error={reverse.error} />}
          {reverse.isSuccess && <p role="status">Rückbuchung erfasst.</p>}
        </div>
      </details>
      {wallet.shortfall_review && (
        <details>
          <summary className="cursor-pointer text-accent">Fehlbetrag klären</summary>
          <div className="mt-3 grid gap-3">
            <p>
              Der Betreiber trägt {eur(wallet.shortfall_cents / 100)}. Der Abschluss zum{" "}
              {date(wallet.business_date)} beendet die Prüfung. Guthaben und Monatslimit bestimmen
              anschließend die Freigabe.
            </p>
            <Field
              label="Ergebnis der Prüfung"
              value={resolution}
              onChange={(v) => {
                setResolution(v);
                close.reset();
              }}
            />
            <Button isDisabled={!resolution.trim() || close.isPending} onPress={() => close.mutate()}>
              Prüfung abschließen
            </Button>
            {close.error && <Problem error={close.error} />}
          </div>
        </details>
      )}
      {close.isSuccess && <p role="status">Prüfung abgeschlossen.</p>}
    </>
  );
}
