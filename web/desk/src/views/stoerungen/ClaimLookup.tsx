import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useRef, useState } from "react";
import { ApiError, contractd, ok } from "../../api/client";
import type { components } from "../../api/contractd.gen";
import { Button, Card, Problem } from "../../ui/bits";

import { ClaimReceipt } from "./ClaimReceipt";

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export function ClaimLookup() {
  const input = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState("");
  const [invalid, setInvalid] = useState(false);
  const lookup = useMutation({
    gcTime: 0,
    mutationFn: (request: string) =>
      ok<components["schemas"]["OutageClaimLookup"]>(
        "contractd",
        contractd.GET("/outage-claims/{request}", {
          params: { path: { request } },
          cache: "no-store",
        }),
      ),
  });
  const missing = lookup.error instanceof ApiError && lookup.error.status === 404;
  const result = lookup.data;

  function edit(text: string) {
    setValue(text);
    setInvalid(false);
    lookup.reset();
  }

  return (
    <Card title="Antrag finden">
      <form
        className="flex flex-wrap items-end gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          const receipt = value.trim();
          if (!uuid.test(receipt)) {
            setInvalid(true);
            input.current?.focus();
            return;
          }
          if (!lookup.isPending) lookup.mutate(receipt.toLowerCase());
        }}
      >
        <label className="grid w-full gap-1 sm:max-w-sm">
          Eingangsbeleg
          <input
            ref={input}
            className="min-w-0 rounded-control border border-control-edge bg-surface-raised px-3 py-2 num text-body"
            value={value}
            onChange={(event) => edit(event.target.value)}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            aria-invalid={invalid || undefined}
            aria-describedby={invalid ? "claim-lookup-format" : undefined}
          />
        </label>
        <Button type="submit" variant="primary" isDisabled={lookup.isPending}>
          Antrag suchen
        </Button>
        {value && (
          <Button
            onPress={() => {
              edit("");
              input.current?.focus();
            }}
          >
            Suche leeren
          </Button>
        )}
      </form>
      {invalid && (
        <p id="claim-lookup-format" role="alert" className="mt-2 text-body">
          Geben Sie die vollständige Belegnummer mit Bindestrichen ein.
        </p>
      )}
      <p role="status" className="text-body">
        {lookup.isPending && "Eingangsbeleg wird gesucht …"}
        {missing && "Zu diesem Eingangsbeleg wurde kein Antrag gefunden."}
        {result && "Antrag gefunden."}
      </p>
      {lookup.error && !missing && <Problem error={lookup.error} />}
      {result && (
        <div className="mt-2 grid gap-1">
          <ClaimReceipt claim={result.claim} />
          <Link className="w-fit text-accent underline" to="/stoerungen/$id" params={{ id: result.case_id }}>
            Zugehörigen Störungsfall öffnen
          </Link>
        </div>
      )}
    </Card>
  );
}
