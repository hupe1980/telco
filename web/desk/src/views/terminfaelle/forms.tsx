import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useSearch } from "@tanstack/react-router";
import { cloneElement, type ReactElement, useId, useRef, useState } from "react";
import { contractd, ok } from "../../api/client";
import type { components } from "../../api/contractd.gen";
import { berlinInstants } from "../../lib/berlin-time";
import { date } from "../../lib/format";
import { Button, Card, Page, Problem } from "../../ui/bits";

export type Case = components["schemas"]["AppointmentCase"];
type Evidence = components["schemas"]["AppointmentEvidence"];
type Kind = Case["evidence"][number]["kind"];
export const names: Record<Kind, string> = {
  agreed: "Termin vereinbart",
  failed: "Besuch ausgefallen",
  done: "Arbeit erledigt",
  "called-off": "Termin abgesagt",
};
// The appointment@1 status for each kind the Desk records.
const statuses = {
  agreed: "confirmed",
  failed: "failed",
  done: "completed",
  "called-off": "cancelled",
} as const;
export const parties = {
  customer: "Kunde",
  firm: "Ausführende Firma",
  client: "Auftraggeber",
  nobody: "Weder Anbieter noch Kunde",
};
// Who called a visit off (`cancelled_by`): the firm and its client are the provider's side.
export const cancellers = {
  client: "Anbieter",
  firm: "Ausführende Firma",
  customer: "Kunde",
};
const calledOffAt = new Intl.DateTimeFormat("de-DE", {
  timeZone: "Europe/Berlin",
  dateStyle: "medium",
  timeStyle: "short",
});
/** „04.11.2026, 07:15" in Berlin from a UTC instant. */
export function calledOff(instant: string) {
  return calledOffAt.format(new Date(instant));
}
const input =
  "w-full min-w-0 rounded-control border border-control-edge bg-surface-raised px-3 py-2 text-text";
const uuidPattern = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";

function Control({ label, children }: { label: string; children: ReactElement<{ id?: string }> }) {
  const id = useId();
  return (
    <div className="grid content-start gap-1 text-body">
      <label htmlFor={id}>{label}</label>
      {cloneElement(children, { id })}
    </div>
  );
}

function value(data: FormData, key: string) {
  return String(data.get(key) ?? "").trim();
}

export function NeuerTerminfall() {
  const { anschluss } = useSearch({ from: "/terminfaelle/neu" });
  const navigate = useNavigate();
  const cache = useQueryClient();
  const [visit] = useState(() => crypto.randomUUID());
  const save = useMutation({
    mutationFn: (data: FormData) =>
      ok<Case>(
        "contractd",
        contractd.POST("/appointment-cases", {
          body: {
            id: value(data, "id"),
            subscription: value(data, "subscription"),
            monthly_fee: value(data, "fee").replace(",", "."),
            tariff_reference: value(data, "tariff"),
            ...(value(data, "sender") ? { sender: value(data, "sender") } : {}),
          },
        }),
      ),
    onSuccess: async (item) => {
      cache.setQueryData(["appointment-case", item.id], item);
      await cache.invalidateQueries({ queryKey: ["appointment-cases"] });
      await navigate({ to: "/terminfaelle/$id", params: { id: item.id } });
    },
  });
  return (
    <Page
      title="Terminfall eröffnen"
      actions={
        <Link className="text-accent underline" to="/terminfaelle">
          Zur Fallliste
        </Link>
      }
    >
      <Card title="Anschluss und Tarif">
        <form
          className="grid max-w-2xl gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate(new FormData(e.currentTarget));
          }}
        >
          <Control label="Anschluss-ID">
            <input
              className={input}
              name="subscription"
              defaultValue={anschluss ?? ""}
              pattern={uuidPattern}
              required
            />
          </Control>
          <Control label="Besuchs-ID">
            <input
              className={input}
              name="id"
              defaultValue={visit}
              pattern={uuidPattern}
              aria-describedby="visit-help"
              required
            />
          </Control>
          <p className="text-body text-text-2" id="visit-help">
            Für eine externe Meldung die vereinbarte Besuchs-ID übernehmen. Für eine manuelle Erfassung ist
            eine ID vorbelegt.
          </p>
          <div className="grid gap-4 sm:grid-cols-2">
            <Control label="Vertraglicher Monatspreis (€)">
              <input
                name="fee"
                className={input}
                inputMode="decimal"
                pattern={"[0-9]+([.,][0-9]{1,2})?"}
                placeholder="60,00"
                required
              />
            </Control>
            <Control label="Tarifnachweis">
              <input
                name="tariff"
                maxLength={200}
                className={input}
                placeholder="Vertrags- oder Belegreferenz"
                required
              />
            </Control>
          </div>
          <Control label="Meldeschlüssel (optional)">
            <input name="sender" className={input} placeholder="Name des Feld- oder Integrationsschlüssels" />
          </Control>
          {save.error && <Problem error={save.error} />}
          <div>
            <Button type="submit" variant="primary" isDisabled={save.isPending}>
              {save.isPending ? "Wird eröffnet …" : "Fall eröffnen"}
            </Button>
          </div>
        </form>
      </Card>
    </Page>
  );
}

export function EvidenceForm({ id, update }: { id: string; update: (item: Case) => void }) {
  const cache = useQueryClient();
  const [kind, setKind] = useState<Kind>("agreed");
  const [revision, setRevision] = useState(0);
  const receipt = useRef<{ signature: string; id: string } | null>(null);
  const mutation = useMutation({
    mutationFn: (form: FormData) => {
      const responsible = value(form, "responsible") as keyof typeof parties | "";
      const by = value(form, "by") as keyof typeof cancellers | "";
      const at = berlinInstants(value(form, "at"))[0]?.instant;
      const data: Evidence["data"] = {
        profile: "appointment@1",
        client_reference: id,
        status: statuses[kind],
        on: { date: value(form, "on"), zone: "Europe/Berlin" },
        ...(value(form, "performer") ? { performer: value(form, "performer") } : {}),
        ...(kind === "agreed"
          ? {
              ...(value(form, "from") ? { from: value(form, "from") } : {}),
              ...(value(form, "until") ? { until: value(form, "until") } : {}),
            }
          : {
              ...(value(form, "reason") ? { reason: value(form, "reason") } : {}),
              ...(kind === "failed"
                ? {
                    ...(form.has("disputed") ? { disputed: true } : {}),
                    ...(responsible ? { responsible } : {}),
                  }
                : {}),
              ...(kind === "called-off"
                ? {
                    ...(by ? { cancelled_by: by } : {}),
                    ...(at ? { cancelled_at: at } : {}),
                  }
                : {}),
            }),
      };
      const signature = JSON.stringify([id, kind, data]);
      if (receipt.current?.signature !== signature) receipt.current = { signature, id: crypto.randomUUID() };
      const body: Evidence = {
        specversion: "1.0",
        id: receipt.current.id,
        source: "urn:telco:desk",
        type: "de.telco.desk.appointment",
        subject: id,
        dataschema: "urn:open-utility-stack:appointment:1",
        data,
      };
      return ok<Case | { id: string; received: true }>(
        "contractd",
        contractd.POST("/appointment-cases/{id}/evidence", { params: { path: { id } }, body }),
      );
    },
    onSuccess: (item) => {
      receipt.current = null;
      setRevision((v) => v + 1);
      if ("state" in item) update(item);
      else void cache.invalidateQueries({ queryKey: ["appointment-case", id] });
    },
  });
  return (
    <Card title="Nachweis erfassen">
      <form
        key={revision}
        className="grid gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          mutation.mutate(new FormData(e.currentTarget));
        }}
      >
        <Control label="Meldung">
          <select className={input} value={kind} onChange={(e) => setKind(e.target.value as Kind)}>
            {Object.entries(names).map(([k, v]) => (
              <option key={k} value={k}>
                {v}
              </option>
            ))}
          </select>
        </Control>
        <div className="grid gap-3 sm:grid-cols-2">
          <Control label={kind === "called-off" ? "Tag der Absage" : "Besuchstag"}>
            <input name="on" type="date" required className={input} />
          </Control>
          <Control label="Ausführende Firma (optional)">
            <input name="performer" maxLength={120} className={input} />
          </Control>
        </div>
        {kind === "agreed" ? (
          <div className="grid grid-cols-2 gap-3">
            <Control label="Zeitfenster von (optional)">
              <input type="time" name="from" className={input} />
            </Control>
            <Control label="Zeitfenster bis (optional)">
              <input type="time" name="until" className={input} />
            </Control>
          </div>
        ) : (
          <Control label="Vermerk (optional)">
            <textarea name="reason" maxLength={200} className={input} />
          </Control>
        )}
        {kind === "called-off" && (
          <>
            <div className="grid gap-3 sm:grid-cols-2">
              <Control label="Abgesagt durch">
                <select name="by" className={input}>
                  <option value="">Unbekannt</option>
                  {Object.entries(cancellers).map(([v, l]) => (
                    <option key={v} value={v}>
                      {l}
                    </option>
                  ))}
                </select>
              </Control>
              <Control label="Zeitpunkt der Absage (optional)">
                <input type="datetime-local" name="at" className={input} />
              </Control>
            </div>
            <p className="text-body text-text-2">
              Eine Absage durch Anbieter oder ausführende Firma am zuletzt vereinbarten Besuchstag gilt als
              versäumter Termin (§ 58 Abs. 4 TKG). Fehlen Absender oder Zeitpunkt, ist der Fall zu prüfen.
            </p>
          </>
        )}
        {kind === "failed" && (
          <>
            <Control label="Gemeldete Verantwortung">
              <select name="responsible" className={input}>
                <option value="">Ungeklärt</option>
                {Object.entries(parties).map(([v, l]) => (
                  <option key={v} value={v}>
                    {l}
                  </option>
                ))}
              </select>
            </Control>
            <label className="flex items-center gap-2 text-body">
              <input type="checkbox" name="disputed" />
              Verantwortung ist strittig
            </label>
          </>
        )}
        {mutation.error && <Problem error={mutation.error} />}
        {mutation.isSuccess && (
          <p role="status" className="text-body text-text-2">
            Nachweis gespeichert.
          </p>
        )}
        <div>
          <Button type="submit" isDisabled={mutation.isPending}>
            Nachweis speichern
          </Button>
        </div>
      </form>
    </Card>
  );
}

export function DecisionForm({ item, update }: { item: Case; update: (item: Case) => void }) {
  const id = item.id;
  const [outcome, setOutcome] = useState("");
  const dates = item.decision_dates;
  const save = useMutation({
    mutationFn: (form: FormData) =>
      ok<Case>(
        "contractd",
        contractd.POST("/appointment-cases/{id}/decision", {
          params: { path: { id } },
          body: {
            ...(value(form, "incident_on") ? { incident_on: value(form, "incident_on") } : {}),
            provider_responsible: value(form, "party") === "provider",
            reason: value(form, "reason"),
          },
        }),
      ),
    onSuccess: update,
  });
  return (
    <Card title="Verantwortung klären" tone="info">
      <form
        className="grid gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate(new FormData(e.currentTarget));
        }}
      >
        {item.evidence.some((report) => report.data.responsible === "nobody") && (
          <p className="text-body">
            Der Bericht nennt weder den Anbieter noch den Kunden als Verursacher. Prüfen Sie anhand der
            Nachweise, wer den vereinbarten Termin versäumt hat und ob der Kunde das Versäumnis zu vertreten
            hat.
          </p>
        )}
        {item.evidence.some((report) => report.kind === "called-off") && (
          <p className="text-body">
            Der Termin wurde abgesagt. Prüfen Sie, wer ihn abgesagt hat, wann und ob die Absage den zuletzt
            vereinbarten Besuchstag betrifft. Hat der Kunde abgesagt, entsteht kein Anspruch.
          </p>
        )}
        <Control label="Ergebnis der Prüfung">
          <select
            className={input}
            name="party"
            required
            value={outcome}
            onChange={(e) => setOutcome(e.target.value)}
          >
            <option value="" disabled>
              Ergebnis wählen
            </option>
            <option value="provider">
              Anbieter hat den Termin versäumt, Kunde hat dies nicht zu vertreten
            </option>
            <option value="other">Voraussetzungen für eine Terminentschädigung fehlen</option>
          </select>
        </Control>
        {outcome === "provider" && dates.length > 1 && (
          <Control label="Belegter Besuchstag">
            <select className={input} name="incident_on" required defaultValue="">
              <option value="" disabled>
                Besuchstag wählen
              </option>
              {dates.map((day) => (
                <option key={day} value={day}>
                  {date(day)}
                </option>
              ))}
            </select>
          </Control>
        )}
        <Control label="Begründung der Entscheidung">
          <textarea required name="reason" maxLength={500} className={input} />
        </Control>
        {save.error && <Problem error={save.error} />}
        <div>
          <Button type="submit" isDisabled={save.isPending}>
            Entscheidung festhalten
          </Button>
        </div>
      </form>
    </Card>
  );
}
