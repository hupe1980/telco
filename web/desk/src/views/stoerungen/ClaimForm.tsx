import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useRef, useState } from "react";
import { ApiError, contractd, ok } from "../../api/client";
import type { components } from "../../api/contractd.gen";
import { berlinInstants } from "../../lib/berlin-time";
import { Button, Card, Problem } from "../../ui/bits";
import { ClaimReceipt } from "./ClaimReceipt";

type Intake = components["schemas"]["OutageIntake"];
type Case = components["schemas"]["OutageCase"];
const control = "mt-1 w-full rounded-control border border-control-edge bg-surface px-3 py-2 text-text";

const utf8 = new TextEncoder();
function referenceProblem(value: string) {
  if (!value) return "";
  if (!value.trim()) return "Geben Sie die Referenz vom Originalbeleg ein.";
  if (utf8.encode(value.trim()).length > 160)
    return "Die Eingangsreferenz darf höchstens 160 UTF-8-Bytes umfassen.";
  if (/\p{Cc}/u.test(value.trim())) return "Entfernen Sie die Steuerzeichen aus der Eingangsreferenz.";
  return "";
}

function focusReceipt(node: HTMLDivElement | null) {
  node?.focus();
}

export function ClaimForm({ id, hasClaim }: { id: string; hasClaim: boolean }) {
  const client = useQueryClient();
  const [request, setRequest] = useState(() => (hasClaim ? null : crypto.randomUUID()));
  const [local, setLocal] = useState("");
  const [occurrence, setOccurrence] = useState("");
  const [reference, setReference] = useState("");
  const referenceError = referenceProblem(reference);
  const [submitted, setSubmitted] = useState<Intake | null>(null);
  const focusNew = useRef(false);
  const choices = berlinInstants(local);
  const gap = local !== "" && !choices.length;
  const record = useMutation({
    gcTime: 0,
    mutationFn: async ({ key, body }: { key: string; body: Intake }) => {
      const result = await ok<Case>(
        "contractd",
        contractd.PUT("/outage-cases/{case}/claims/{request}", {
          params: { path: { case: id, request: key } },
          body,
        }),
      );
      const claim = result?.claim;
      if (
        result?.id !== id ||
        claim?.id !== key ||
        claim.channel !== body.channel ||
        Date.parse(claim.received_at) !== Date.parse(body.received_at)
      ) {
        throw new ApiError(
          "contractd",
          0,
          "outage.receipt",
          "Der Eingangsbeleg konnte nicht bestätigt werden.",
        );
      }
      return claim;
    },
    onSuccess: () => {
      void client.invalidateQueries({ queryKey: ["outage-case", id] });
      void client.invalidateQueries({ queryKey: ["outage-cases"] });
    },
  });

  const conflict = record.error instanceof ApiError && record.error.status === 409;

  function start() {
    focusNew.current = true;
    record.reset();
    setLocal("");
    setOccurrence("");
    setReference("");
    setSubmitted(null);
    setRequest(crypto.randomUUID());
  }

  function send(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!request || record.isPending || conflict) return;
    let body = submitted;
    if (!body) {
      const instant =
        choices.length === 1
          ? choices[0]?.instant
          : choices.find((choice) => choice.instant === occurrence)?.instant;
      if (!instant || !reference.trim() || referenceError) return;
      const form = new FormData(event.currentTarget);
      body = {
        channel: form.get("channel") as Intake["channel"],
        received_at: instant,
        reference: reference.trim(),
      };
      setSubmitted(body);
    }
    record.mutate(
      { key: request, body },
      {
        onError: (error) => {
          // A refusal before the first commit lets the operator correct the evidence.
          if (
            !submitted &&
            error instanceof ApiError &&
            error.status === 422 &&
            error.code === "outage.invalid"
          ) {
            setSubmitted(null);
          }
        },
      },
    );
  }

  if (record.data || !request) {
    return (
      <Card title={record.data ? "Eingangsbeleg" : undefined} tone={record.data ? "done" : undefined}>
        {record.data && (
          <div role="status" tabIndex={-1} ref={focusReceipt} className="mb-3 grid gap-1">
            <p>Antrag erfasst.</p>
            <ClaimReceipt claim={record.data} />
          </div>
        )}
        <Button onPress={start}>Weiteren Antrag nachtragen</Button>
      </Card>
    );
  }

  return (
    <Card title="Antrag nachtragen">
      <form
        className="grid gap-3"
        onSubmit={send}
        onChange={() => {
          if (!submitted && record.isError) record.reset();
        }}
      >
        <fieldset className="grid gap-3" disabled={Boolean(submitted)}>
          <label>
            Eingangsweg
            <select
              name="channel"
              className={control}
              ref={(node) => {
                if (node && focusNew.current) {
                  node.focus();
                  focusNew.current = false;
                }
              }}
            >
              <option value="phone">Telefon</option>
              <option value="mail">Schriftlich</option>
              <option value="desk">Persönlich</option>
            </select>
          </label>
          <label>
            Ursprünglicher Eingang (Berliner Zeit)
            <input
              className={control}
              type="datetime-local"
              step="any"
              value={local}
              required
              aria-invalid={gap || undefined}
              aria-describedby={gap ? "intake-time-gap" : undefined}
              onChange={(event) => {
                setLocal(event.target.value);
                setOccurrence("");
              }}
            />
          </label>
          {gap && (
            <p id="intake-time-gap" role="alert" className="text-body">
              Diese Ortszeit gibt es in Berlin nicht. Prüfen Sie die Uhrzeit auf dem Originalbeleg.
            </p>
          )}
          {choices.length === 2 && (
            <fieldset className="grid gap-1">
              <legend className="font-semibold">
                Diese Uhrzeit kommt zweimal vor. Welcher Eingang ist belegt?
              </legend>
              {choices.map((choice, index) => (
                <label key={choice.instant} className="flex items-center gap-2">
                  <input
                    type="radio"
                    name="occurrence"
                    required
                    checked={occurrence === choice.instant}
                    onChange={() => setOccurrence(choice.instant)}
                  />
                  {index === 0 ? "Erste" : "Zweite"} Uhrzeit ({choice.offset})
                </label>
              ))}
            </fieldset>
          )}
          <label>
            Eingangsreferenz
            <input
              className={control}
              name="reference"
              required
              value={reference}
              aria-invalid={Boolean(referenceError) || undefined}
              aria-describedby={referenceError ? "intake-reference-error" : undefined}
              onChange={(event) => setReference(event.target.value)}
            />
          </label>
          {referenceError && (
            <p id="intake-reference-error" role="alert" className="text-body">
              {referenceError}
            </p>
          )}
        </fieldset>
        {record.error && <Problem error={record.error} />}
        {submitted && (
          <div role="status" className="text-body">
            <p>
              {conflict
                ? "Zu dieser Nummer liegen andere Angaben vor. Prüfen Sie den Eingangsbeleg in der Fallliste."
                : record.isError
                  ? "Eingang unbestätigt. Senden Sie den Antrag erneut oder suchen Sie mit dieser Nummer in der Fallliste."
                  : "Antrag wird übermittelt …"}
            </p>
            <p className="break-all num">{request}</p>
          </div>
        )}
        {!conflict && (
          <div>
            <Button
              type="submit"
              variant="primary"
              isDisabled={
                record.isPending || gap || Boolean(referenceError) || (choices.length === 2 && !occurrence)
              }
            >
              {submitted && record.isError ? "Denselben Antrag erneut senden" : "Antrag erfassen"}
            </Button>
          </div>
        )}
      </form>
    </Card>
  );
}
