import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { components } from "../api/agentd.gen";
import { ApiError, agentd, ok } from "../api/client";
import { Button, Problem } from "../ui/bits";

type Draft = components["schemas"]["Draft"];

/**
 * An optional AI reply draft for one confirmed line. agentd shows it only when every
 * number in it occurs in the line's briefing; it is labelled as machine-written and can
 * only be copied, never sent from here.
 */
export function ReplyDraft({ bill, line }: { bill: string; line: number }) {
  const client = useQueryClient();
  const key = ["reply-draft", bill, line];
  const path = "/drafts/{bill}/{line}";
  const params = { path: { bill, line } };
  const [copied, setCopied] = useState(false);
  const query = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => ok<Draft>("agentd", agentd.GET(path, { params, signal })),
    retry: false,
    gcTime: 0,
    refetchInterval: (q) => (q.state.data?.status === "running" ? 2000 : false),
  });
  const action = useMutation({
    mutationFn: (method: "PUT" | "DELETE") =>
      ok<Draft>("agentd", method === "PUT" ? agentd.PUT(path, { params }) : agentd.DELETE(path, { params })),
    onSuccess: (data) => client.setQueryData(key, data),
  });
  // No drafter configured: the edge answers 404 and the Desk shows the rules alone.
  if (query.error instanceof ApiError && query.error.status === 404) return null;
  if (query.error) return <Problem error={query.error} />;
  const draft = query.data;
  if (!draft || draft.status === "unavailable") return null;
  return (
    <div className="grid gap-2 rounded-xl border border-line bg-raise p-3" aria-live="polite">
      {draft.status === "ready" && (
        <Button isDisabled={action.isPending} onPress={() => action.mutate("PUT")}>
          Antwort entwerfen (KI)
        </Button>
      )}
      {draft.status === "running" && (
        <>
          <p>Der Entwurf wird geschrieben. Sie können die Rechnung schließen.</p>
          <Button isDisabled={action.isPending} onPress={() => action.mutate("DELETE")}>
            Entwurf stoppen
          </Button>
        </>
      )}
      {draft.status === "completed" && draft.draft && (
        <>
          <p className="text-xs font-medium uppercase tracking-wide text-muted">
            KI-Entwurf · jede Zahl stammt aus der Begründung
          </p>
          <blockquote className="whitespace-pre-line border-l-2 border-accent pl-3">{draft.draft}</blockquote>
          <Button
            variant="quiet"
            onPress={() => {
              void navigator.clipboard?.writeText(draft.draft ?? "").then(() => setCopied(true));
            }}
          >
            {copied ? "Kopiert" : "Entwurf kopieren"}
          </Button>
        </>
      )}
      {draft.status === "withheld" && (
        <p>
          Entwurf zurückgehalten
          {draft.value ? `: Die Zahl „${draft.value}“ steht nicht in der Begründung.` : "."} Antworten Sie mit
          der Begründung oben.
        </p>
      )}
      {draft.status === "failed" && <p>Kein Entwurf möglich. Antworten Sie mit der Begründung oben.</p>}
      {draft.status === "cancelled" && <p>Entwurf gestoppt.</p>}
      {action.error && <Problem error={action.error} />}
    </div>
  );
}
