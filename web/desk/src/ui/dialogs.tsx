import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { contractd, ok } from "../api/client";
import type { ErasureBasis } from "../api/types";
import { Button, Field, Problem, Sheet } from "./bits";

/** The invoice address on a billing account: contractd's dated change. */
export function EmailDialog({
  account,
  current,
  onDone,
}: {
  account: string;
  current: string | null;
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
      <Button onPress={() => setOpen(true)}>Rechnungs-E-Mail</Button>
      <Sheet isOpen={open} onOpenChange={setOpen} title="Rechnungs-E-Mail">
        <p className="text-text-2">
          Dorthin schickt das Kontosystem die Rechnungen; der Tag einer neuen Adresse gilt als Zustimmung zur
          Rechnung per E-Mail. Ohne Adresse gehen sie mit der Post, an Geschäftskunden nur per PEPPOL.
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
        <p>
          Name, Anschrift und Rechnungs-E-Mail, die Angaben aus Kündigungen und die Freitexte von
          Terminnachweisen werden endgültig gelöscht. Das lässt sich nicht rückgängig machen.
        </p>
        <p className="text-text-2">
          Abrechnungen bleiben, solange das Gesetz es verlangt; Rechnungen und Mandate löscht das Kontosystem.
          Nur möglich, wenn alle Verträge beendet sind.
        </p>
        <Field label="Referenz der Löschanfrage" value={reference} onChange={setReference} autoFocus />
        <label className="grid gap-1">
          <span className="text-text-2">Grundlage</span>
          <select
            value={basis}
            onChange={(e) => setBasis(e.target.value as ErasureBasis)}
            className="w-full min-w-0 rounded-control border border-control-edge bg-surface-raised px-3 py-2"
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
