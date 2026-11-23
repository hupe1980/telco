import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { contractd, ok } from "../api/client";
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
