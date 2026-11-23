import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { billd, contractd, ok } from "../api/client";
import type { Health, Hold } from "../api/types";
import { date, month } from "../lib/format";
import { Badge, Card, Empty, Loading, Page, Problem } from "../ui/bits";
import { EmailDialog } from "../ui/dialogs";

const REASONS: Record<string, string> = {
  "bill.einvoice-invalid": "Die E-Rechnung wäre ungültig",
  "bill.no-einvoice": "Geschäftskunde ohne Weg für die E-Rechnung",
  "bill.unknown-book": "Das Preisbuch ist nicht geladen",
  "bill.mixed-prices": "Brutto- und Nettopreisbuch an einem Konto",
  "document.payment-invalid": "Die Zahlungsangaben sind unvollständig",
  "document.issuer-invalid": "Die Betreiberangaben sind unvollständig",
};

/** What a fix asks for, in words. */
const FIELDS: Record<string, string> = {
  invoice_email: "Die Rechnungs-E-Mail fehlt",
  buyer_reference: "Die Leitweg-ID fehlt",
  book_version: "Das Preisbuch ist nicht geladen",
};

function HoldRow({ h, onFixed }: { h: Hold; onFixed: () => void }) {
  return (
    <li className="grid gap-3 py-3 sm:grid-cols-[1fr_auto] sm:items-center">
      <div>
        <p className="font-medium">
          <Link to="/konten/$account" params={{ account: h.billing_account }} className="hover:text-accent">
            {h.name}
          </Link>{" "}
          <span className="font-mono text-sm text-muted">{h.customer_number}</span>
        </p>
        <p className="text-sm text-muted">
          {month(h.period)} · {REASONS[h.code] ?? h.code} · seit {date(h.since)}
        </p>
        {h.fix ? (
          <p className="mt-1 text-sm">
            {FIELDS[h.fix.field] ?? "Zu setzen"}:{" "}
            <code className="rounded bg-soft px-1 font-mono">{h.fix.field}</code>
          </p>
        ) : (
          h.rules.length > 0 && <p className="mt-1 text-sm text-muted">Regeln: {h.rules.join(", ")}</p>
        )}
      </div>
      <div className="flex flex-wrap gap-2 sm:justify-end">
        {h.fix?.field === "invoice_email" && (
          <EmailDialog account={h.billing_account} current={null} label="E-Mail eintragen" onDone={onFixed} />
        )}
        <Link
          to="/konten/$account"
          params={{ account: h.billing_account }}
          className="rounded-full border border-line px-3 py-1.5 text-sm hover:bg-soft"
        >
          Zum Konto →
        </Link>
      </div>
    </li>
  );
}

export function Eingang() {
  const qc = useQueryClient();
  const holds = useQuery({ queryKey: ["holds"], queryFn: () => ok<Hold[]>("billd", billd.GET("/holds")) });
  const health = useQuery({
    queryKey: ["health", "contractd"],
    queryFn: () => ok<Health>("contractd", contractd.GET("/health")),
  });
  const behind = (health.data?.subscribers ?? []).filter((s) => s.pending > 0 || s.paused);
  const open = (holds.data?.length ?? 0) + behind.length;
  return (
    <Page
      title="Eingang"
      lead={
        open === 0 && holds.isSuccess
          ? `Nichts offen. Alle Rechnungen sind erstellt, alle Ereignisse zugestellt. Stand ${new Date(holds.dataUpdatedAt).toLocaleTimeString("de-DE", { hour: "2-digit", minute: "2-digit" })}.`
          : "Was heute eine Person braucht."
      }
    >
      <Card
        title="Rechnungen, die warten"
        aside={holds.data && <Badge tone={holds.data.length ? "warn" : "ok"}>{holds.data.length}</Badge>}
      >
        {holds.isPending && <Loading what="Die Liste" />}
        {holds.isError && <Problem error={holds.error} />}
        {holds.data &&
          (holds.data.length === 0 ? (
            <Empty>Keine Rechnung wartet.</Empty>
          ) : (
            <ul className="divide-y divide-line">
              {holds.data.map((h) => (
                <HoldRow
                  key={`${h.billing_account}-${h.period}`}
                  h={h}
                  onFixed={() => void qc.invalidateQueries()}
                />
              ))}
            </ul>
          ))}
      </Card>
      <Card title="Zustellung an die Abonnenten" aside="contractd → billd und weitere">
        {health.isError && <Problem error={health.error} />}
        {health.data &&
          ((health.data.subscribers ?? []).length === 0 ? (
            <Empty>Keine Abonnenten eingerichtet.</Empty>
          ) : (
            <ul className="divide-y divide-line">
              {(health.data.subscribers ?? []).map((s) => (
                <li key={s.subscriber} className="flex flex-wrap items-center justify-between gap-2 py-2">
                  <span className="font-mono text-sm">{s.subscriber}</span>
                  {s.paused ? (
                    <Badge tone="warn">pausiert · {s.last_error}</Badge>
                  ) : s.pending > 0 ? (
                    <Badge tone="warn">
                      {s.pending} offen{s.last_error ? ` · ${s.last_error}` : ""}
                    </Badge>
                  ) : (
                    <Badge tone="ok">zugestellt</Badge>
                  )}
                </li>
              ))}
            </ul>
          ))}
      </Card>
    </Page>
  );
}
