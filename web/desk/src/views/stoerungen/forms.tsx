import { useMutation } from "@tanstack/react-query";
import type { FormEvent } from "react";
import { contractd, ok } from "../../api/client";
import type { components } from "../../api/contractd.gen";
import { Button, Card, Problem } from "../../ui/bits";

export type Review = components["schemas"]["OutageReview"];
const findings = {
  consumer: "Verbrauchervertrag",
  fixed_fibre_fee: "Konstanter, eindeutig zugeordneter Glasfaser-Monatspreis",
  total_loss: "Durchgehender vollständiger Ausfall",
  replacement: "Nutzbarer Ersatz bereitgestellt",
  customer_responsible: "Kunde für Ausfall oder Fortdauer verantwortlich",
  statutory_exclusion: "Gesetzliche Maßnahme oder Sicherheitsanordnung",
  force_majeure: "Höhere Gewalt",
  prior_settlement: "Frühere Entschädigung für diese Störung",
  offsets_resolved: "Anrechnungen abschließend geklärt",
  settlement_consent: "Kunde stimmt der Kontogutschrift zu",
} as const;

const control = "mt-1 w-full rounded-control border border-control-edge bg-surface px-3 py-2 text-text";
function formValues(event: FormEvent<HTMLFormElement>) {
  event.preventDefault();
  const data = new FormData(event.currentTarget);
  return (key: string) => String(data.get(key) ?? "").trim();
}

function amountInput(label: string, name: string, cents: number | null | undefined) {
  return (
    <label>
      {label}
      <input
        name={name}
        type="text"
        inputMode="decimal"
        pattern="[0-9]{1,9}([,.][0-9]{1,2})?"
        defaultValue={cents == null ? "" : (cents / 100).toFixed(2).replace(".", ",")}
        className={control}
      />
    </label>
  );
}
function cents(value: string) {
  if (!value) return null;
  const [whole, fraction = ""] = value.replace(",", ".").split(".");
  return Number(whole) * 100 + Number(fraction.padEnd(2, "0"));
}

export function ReviewForm({
  id,
  revision,
  observations,
  review,
  update,
}: {
  id: string;
  revision: number;
  observations: { id: string; status: string; observed_at: string }[];
  review?: Review | null;
  update: () => void;
}) {
  const write = useMutation({
    mutationFn: (body: Review) =>
      ok(
        "contractd",
        contractd.PUT("/outage-cases/{case}/reviews/{revision}", {
          params: { path: { case: id, revision } },
          body,
        }),
      ),
    onSuccess: update,
  });
  return (
    <Card title="Sachverhalt prüfen">
      <form
        className="grid gap-4"
        onSubmit={(e) => {
          const value = formValues(e);
          const evidence = Object.fromEntries(Object.keys(findings).map((key) => [key, value(key)])) as Pick<
            Review,
            keyof typeof findings
          >;
          write.mutate({
            ...evidence,
            monthly_fee_cents: cents(value("fee")),
            reduction_cents: cents(value("reduction")),
            fee_reference: value("fee_reference"),
            evidence_reference: value("evidence_reference"),
            reason: value("reason"),
            owner: value("owner"),
            resolved_report: value("resolved_report") || null,
            resolved_repair: value("resolved_repair") || null,
            settlement_cents: cents(value("settlement_cents")),
            settlement_reference: value("settlement_reference") || null,
            settlement_complete: value("settlement_complete") === "on",
          });
        }}
      >
        <fieldset className="grid gap-2 sm:grid-cols-2">
          <legend className="mb-2 font-semibold">Befunde</legend>
          {(Object.keys(findings) as (keyof typeof findings)[]).map((key) => (
            <label key={key}>
              {findings[key]}
              <select className={control} name={key} defaultValue={review?.[key] ?? "unknown"}>
                <option value="unknown">Ungeklärt</option>
                <option value="yes">Ja</option>
                <option value="no">Nein</option>
              </select>
            </label>
          ))}
        </fieldset>
        <div className="grid gap-2 sm:grid-cols-2">
          {amountInput("Monatliches Entgelt (€)", "fee", review?.monthly_fee_cents)}
          {amountInput("Belegte Minderung (€)", "reduction", review?.reduction_cents)}
          <label>
            Preisnachweis
            <input
              className={control}
              name="fee_reference"
              maxLength={160}
              defaultValue={review?.fee_reference ?? ""}
            />
          </label>
          <label>
            Störungsnachweis
            <input
              className={control}
              name="evidence_reference"
              maxLength={160}
              required
              defaultValue={review?.evidence_reference ?? ""}
            />
          </label>
        </div>
        {observations.length > 0 && (
          <details>
            <summary>Quittungen zur Störung abgleichen</summary>
            <div className="grid gap-2 sm:grid-cols-2">
              {(
                [
                  ["resolved_report", "reported", "Bestätigte Erstmeldung"],
                  ["resolved_repair", "fixed", "Bestätigte Entstörung"],
                ] as const
              ).map(([field, status, label]) => (
                <label key={field}>
                  {label}
                  <select className={control} name={field} defaultValue={review?.[field] ?? ""}>
                    <option value="">Keine Auswahl</option>
                    {observations
                      .filter((o) => o.status === status)
                      .map((o) => (
                        <option key={o.id} value={o.id}>
                          {o.observed_at} · {o.id}
                        </option>
                      ))}
                  </select>
                </label>
              ))}
            </div>
          </details>
        )}
        <details open={review?.settlement_reference ? true : undefined}>
          <summary>Bereits geleistete Entschädigung belegen</summary>
          <div className="grid gap-2 sm:grid-cols-2">
            <label>
              Abrechnungsbeleg
              <input
                className={control}
                name="settlement_reference"
                maxLength={160}
                defaultValue={review?.settlement_reference ?? ""}
              />
            </label>
            {amountInput("Bereits gezahlt (€)", "settlement_cents", review?.settlement_cents)}
            <label className="flex items-center gap-2 sm:col-span-2">
              <input
                type="checkbox"
                name="settlement_complete"
                defaultChecked={review?.settlement_complete ?? false}
              />
              Der belegte Ausgleich deckt den gesamten Anspruch.
            </label>
          </div>
        </details>
        <label>
          Begründung und offene Nachweise
          <textarea
            className={control}
            name="reason"
            maxLength={500}
            required
            defaultValue={review?.reason ?? ""}
          />
        </label>
        <label>
          Zuständige Stelle
          <input
            className={control}
            name="owner"
            maxLength={120}
            required
            defaultValue={review?.owner ?? ""}
          />
        </label>
        <div>
          <Button type="submit" variant="primary" isDisabled={write.isPending}>
            Prüfung speichern
          </Button>
        </div>
        {write.error && <Problem error={write.error} />}
      </form>
    </Card>
  );
}
