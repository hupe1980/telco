import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { contractd, ok } from "../api/client";
import type { ErasureBasis } from "../api/types";
import { Button, Field, Problem, Sheet } from "./bits";

/** The invoice address on a billing account: contractd's dated change. */
export function EmailDialog({
  account,
  current,
  label,
  onDone,
}: {
  account: string;
  current: string | null;
  label?: string;
  onDone: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [email, setEmail] = useState(current ?? "");
  const save = useMutation({
    mutationFn: () =>
      ok(
        "contractd",
        contractd.POST("/billing-accounts/{id}/invoice-email", {
          params: { path: { id: account } },
          body: { invoice_email: email || null },
        }),
      ),
    onSuccess: () => {
      setOpen(false);
      onDone();
    },
  });
  return (
    <>
      <Button variant={label ? "primary" : undefined} onPress={() => setOpen(true)}>
        {label ?? "Rechnungs-E-Mail"}
      </Button>
      <Sheet isOpen={open} onOpenChange={setOpen} title="Rechnungs-E-Mail">
        <p className="text-sm text-muted">
          Wohin E-Rechnungen gehen. Eine Rechnung, die darauf wartet, wird beim nächsten Lauf erstellt.
        </p>
        <Field label="E-Mail" type="email" value={email} onChange={setEmail} autoFocus />
        {save.isError && <Problem error={save.error} />}
        <div className="flex justify-end gap-2">
          <Button onPress={() => setOpen(false)}>Abbrechen</Button>
          <Button variant="primary" isDisabled={save.isPending} onPress={() => save.mutate()}>
            Speichern
          </Button>
        </div>
      </Sheet>
    </>
  );
}

const BASES: [ErasureBasis, string][] = [
  ["request", "Antrag der betroffenen Person (Art. 17 Abs. 1 DSGVO)"],
  ["consent-withdrawn", "Einwilligung widerrufen"],
  ["objection", "Widerspruch"],
  ["retention-ended", "Aufbewahrungsfrist abgelaufen"],
  ["order", "Anordnung eines Gerichts oder einer Behörde"],
  ["other", "Anderer Grund"],
];

/** Erases a former customer (Art. 17 DSGVO) after a confirmation naming what goes. */
export function EraseDialog({ customer, onDone }: { customer: string; onDone: () => void }) {
  const [open, setOpen] = useState(false);
  const [reference, setReference] = useState("");
  const [basis, setBasis] = useState<ErasureBasis>("request");
  const erase = useMutation({
    mutationFn: () =>
      ok(
        "contractd",
        contractd.POST("/customers/{id}/erasure", {
          params: { path: { id: customer } },
          body: { reference: reference.trim(), basis },
        }),
      ),
    onSuccess: () => {
      setOpen(false);
      onDone();
    },
  });
  return (
    <>
      <Button variant="danger" onPress={() => setOpen(true)}>
        Kunde löschen
      </Button>
      <Sheet isOpen={open} onOpenChange={setOpen} title="Kunde löschen">
        <p className="text-sm">
          Name, Anschrift, Rechnungs-E-Mail, IBAN und Mandat, die Angaben aus Kündigungen und die Freitexte
          von Terminnachweisen werden endgültig gelöscht. Das lässt sich nicht rückgängig machen.
        </p>
        <p className="text-sm text-muted">
          Rechnungen und Buchungen bleiben, solange das Gesetz es verlangt. Nur möglich, wenn alle Verträge
          beendet sind.
        </p>
        <Field label="Referenz der Löschanfrage" value={reference} onChange={setReference} autoFocus />
        <label className="grid gap-1 text-sm">
          <span className="text-muted">Grundlage</span>
          <select
            value={basis}
            onChange={(e) => setBasis(e.target.value as ErasureBasis)}
            className="w-full min-w-0 rounded-lg border border-line bg-raise px-3 py-2 outline-none focus:border-accent"
          >
            {BASES.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        {erase.isError && <Problem error={erase.error} />}
        <div className="flex justify-end gap-2">
          <Button onPress={() => setOpen(false)}>Abbrechen</Button>
          <Button
            variant="danger"
            isDisabled={!reference.trim() || erase.isPending}
            onPress={() => erase.mutate()}
          >
            Endgültig löschen
          </Button>
        </div>
      </Sheet>
    </>
  );
}
