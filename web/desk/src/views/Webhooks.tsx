import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { billd, contractd, ok } from "../api/client";
import type { Attempt, Filter, Ping, Webhook } from "../api/types";
import { Badge, Button, Card, Empty, Field, Loading, Page, Problem, Sheet, Status } from "../ui/bits";

type Service = "contractd" | "billd";
const SERVICES: { service: Service; what: string }[] = [
  { service: "contractd", what: "Kunden, Verträge, Anschlüsse" },
  { service: "billd", what: "Abrechnung" },
];

// The webhook routes are the same on both services (telco-service serves them), so one
// client type speaks for either.
const api = (s: Service) => (s === "contractd" ? contractd : (billd as unknown as typeof contractd));

/**
 * Event types as people type them, as filters: `bill` is every bill event (prefix
 * `de.telco.bill.`), `contract.ended` one type; a full `de.…` type stays as written.
 */
export function toFilters(text: string): Filter[] {
  const types = text
    .split(",")
    .map((t) => t.trim())
    .filter(Boolean)
    .map((t) => (t.startsWith("de.") ? t : `de.telco.${t}`))
    .map(
      (t): Filter =>
        t.endsWith(".") || t.split(".").length === 3
          ? { prefix: { type: t.endsWith(".") ? t : `${t}.` } }
          : { exact: { type: t } },
    );
  return types.length <= 1 ? types : [{ any: types }];
}

/** Filters in short: `bill.*, contract.ended`; anything else as its JSON. */
export function summary(filters: Filter[]): string {
  if (filters.length === 0) return "alle Ereignisse";
  const short = (f: Filter): string => {
    const prefix = f.prefix as { type?: string } | undefined;
    const exact = f.exact as { type?: string } | undefined;
    if (prefix && Object.keys(prefix).length === 1 && prefix.type)
      return `${prefix.type.replace(/^de\.telco\./, "")}*`;
    if (exact && Object.keys(exact).length === 1 && exact.type) return exact.type.replace(/^de\.telco\./, "");
    if (Array.isArray(f.any)) return (f.any as Filter[]).map(short).join(", ");
    return JSON.stringify(f);
  };
  return filters.map(short).join(" · ");
}

function list(s: Service) {
  return ok<Webhook[]>(s, api(s).GET("/webhooks"));
}

const time = (iso: string) =>
  new Date(iso).toLocaleString("de-DE", { dateStyle: "short", timeStyle: "medium", timeZone: "UTC" });

/** One word for a webhook's state, the way an operator asks: does it arrive? */
function State({ w }: { w: Webhook }) {
  if (w.paused) return <Badge tone="critical">pausiert</Badge>;
  if (w.last_error || w.attempts > 0) return <Badge tone="critical">Fehler · {w.pending} offen</Badge>;
  if (w.pending > 0) return <Badge tone="info">{w.pending} unterwegs</Badge>;
  return <Badge tone="done">nichts offen</Badge>;
}

function Deliveries({ service, name }: { service: Service; name: string }) {
  const log = useQuery({
    queryKey: ["deliveries", service, name],
    queryFn: () =>
      ok<Attempt[]>(
        service,
        api(service).GET("/webhooks/{name}/deliveries", { params: { path: { name }, query: { limit: 20 } } }),
      ),
  });
  if (log.isError) return <Problem error={log.error} />;
  if (!log.data) return <Loading what="Das Protokoll" />;
  if (log.data.length === 0) return <p className="text-body text-text-2">Noch keine Zustellung.</p>;
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-body">
        <caption className="sr-only">Die letzten Zustellversuche an {name}</caption>
        <thead className="text-left text-callout text-text-2">
          <tr>
            <th scope="col" className="py-1 font-normal">
              Zeit (UTC)
            </th>
            <th scope="col" className="py-1 font-normal">
              Ereignis
            </th>
            <th scope="col" className="py-1 text-right font-normal">
              Antwort
            </th>
            <th scope="col" className="py-1 text-right font-normal">
              Dauer
            </th>
          </tr>
        </thead>
        <tbody>
          {log.data.map((a) => {
            const good = a.status !== null && a.status >= 200 && a.status < 300;
            return (
              <tr key={`${a.at}-${a.seq}`} className="border-t border-separator">
                <td className="py-1.5 tabular-nums">{time(a.at)}</td>
                <td className="py-1.5 num text-callout">
                  {a.type.replace(/^de\.telco\./, "")}
                  {a.seq > 0 && <span className="text-text-2"> #{a.seq}</span>}
                </td>
                <td className="py-1.5 text-right">
                  <Badge tone={good ? "done" : "critical"}>{a.status ?? a.error ?? "—"}</Badge>
                </td>
                <td className="py-1.5 text-right tabular-nums text-text-2">{a.ms} ms</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function Row({ service, w }: { service: Service; w: Webhook }) {
  const qc = useQueryClient();
  const [log, setLog] = useState(false);
  // Replaying everything and deleting are asked once more: one press arms, the next acts.
  const [armed, setArmed] = useState<"replay" | "remove" | null>(null);
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["webhooks", service] });
    void qc.invalidateQueries({ queryKey: ["deliveries", service, w.name] });
  };
  const path = { params: { path: { name: w.name } } };
  const ping = useMutation({
    mutationFn: () => ok<Ping>(service, api(service).POST("/webhooks/{name}/test", path)),
    onSuccess: refresh,
  });
  const replay = useMutation({
    mutationFn: () =>
      ok(service, api(service).POST("/webhooks/{name}/replay", { ...path, body: { after: 0 } })),
    onSuccess: refresh,
  });
  const remove = useMutation({
    mutationFn: () => ok(service, api(service).DELETE("/webhooks/{name}", path)),
    onSuccess: refresh,
  });
  const error = ping.error ?? replay.error ?? remove.error;
  return (
    <li className="grid gap-2 border-t border-separator py-3 first:border-t-0 first:pt-0">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <p className="font-semibold">
            {w.name}{" "}
            {w.configured ? (
              <Badge>konfiguriert</Badge>
            ) : (
              <span className="text-body font-normal text-text-2">von {w.owner}</span>
            )}
          </p>
          <p className="truncate num text-callout text-text-2">{w.url}</p>
          <p className="text-callout text-text-2">{summary(w.filters)}</p>
        </div>
        <State w={w} />
      </div>
      {w.last_error && <Status tone="critical">Zuletzt: {w.last_error}</Status>}
      {!w.configured && (
        <div className="flex flex-wrap gap-2">
          <Button isDisabled={ping.isPending} onPress={() => ping.mutate()}>
            Testen
          </Button>
          <Button onPress={() => setLog(!log)} aria-expanded={log}>
            Protokoll
          </Button>
          <Button
            isDisabled={replay.isPending}
            onPress={() => {
              if (armed === "replay") {
                setArmed(null);
                replay.mutate();
              } else setArmed("replay");
            }}
          >
            {armed === "replay" ? "Alles jetzt erneut senden" : "Alles erneut zustellen"}
          </Button>
          <Button
            variant="danger"
            isDisabled={remove.isPending}
            onPress={() => {
              if (armed === "remove") {
                setArmed(null);
                remove.mutate();
              } else setArmed("remove");
            }}
          >
            {armed === "remove" ? "Endgültig löschen" : "Löschen"}
          </Button>
        </div>
      )}
      {ping.data && (
        <Status role="status" tone={ping.data.delivered ? "done" : "critical"}>
          {ping.data.delivered
            ? `Test zugestellt: ${ping.data.status} in ${ping.data.ms} ms.`
            : `Test nicht zugestellt: ${ping.data.status ?? ping.data.error ?? "keine Antwort"}.`}
        </Status>
      )}
      {replay.isSuccess && (
        <p role="status" className="text-body text-text-2">
          Alles wird noch einmal zugestellt, in Reihenfolge.
        </p>
      )}
      {error && <Problem error={error} />}
      {log && <Deliveries service={service} name={w.name} />}
    </li>
  );
}

/** A new webhook: name, URL, event types; the secret is shown once, with a copy button. */
function Create({ service }: { service: Service }) {
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [types, setTypes] = useState("");
  const [copied, setCopied] = useState(false);
  const create = useMutation({
    mutationFn: () =>
      ok<{ secret: string }>(
        service,
        api(service).POST("/webhooks", {
          body: {
            name,
            url,
            filters: toFilters(types),
          },
        }),
      ),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ["webhooks", service] }),
  });
  const close = (o: boolean) => {
    setOpen(o);
    if (!o) {
      create.reset();
      setName("");
      setUrl("");
      setTypes("");
      setCopied(false);
    }
  };
  return (
    <>
      <Button variant="primary" onPress={() => setOpen(true)}>
        Webhook anlegen
      </Button>
      <Sheet isOpen={open} onOpenChange={close} title={`Webhook bei ${service}`}>
        {create.data ? (
          <>
            <p className="text-body">
              Das Signaturgeheimnis wird <strong>nur jetzt</strong> angezeigt. Der Empfänger prüft damit jede
              Zustellung.
            </p>
            <code className="block break-all rounded-control bg-fill p-3 text-callout">
              {create.data.secret}
            </code>
            <div className="flex justify-end gap-2">
              <Button
                onPress={() => {
                  void navigator.clipboard?.writeText(create.data.secret).then(() => setCopied(true));
                }}
              >
                {copied ? "Kopiert" : "Kopieren"}
              </Button>
              <Button variant="primary" onPress={() => close(false)}>
                Fertig
              </Button>
            </div>
          </>
        ) : (
          <>
            <Field label="Name" value={name} onChange={setName} placeholder="crm" autoFocus />
            <Field
              label="URL"
              type="url"
              value={url}
              onChange={setUrl}
              placeholder="https://crm.example/telco"
            />
            <Field
              label="Ereignisse (leer: alle)"
              value={types}
              onChange={setTypes}
              placeholder={service === "billd" ? "bill.sealed" : "contract, customer.moved"}
            />
            {create.isError && <Problem error={create.error} />}
            <div className="flex justify-end gap-2">
              <Button onPress={() => close(false)}>Abbrechen</Button>
              <Button
                variant="primary"
                isDisabled={create.isPending || !name || !url}
                onPress={() => create.mutate()}
              >
                Anlegen
              </Button>
            </div>
          </>
        )}
      </Sheet>
    </>
  );
}

function ServiceCard({ service, what }: { service: Service; what: string }) {
  const hooks = useQuery({ queryKey: ["webhooks", service], queryFn: () => list(service) });
  return (
    <Card title={`${service} · ${what}`} aside={<Create service={service} />}>
      {hooks.isError && <Problem error={hooks.error} />}
      {hooks.isPending && <Loading what="Die Webhooks" />}
      {hooks.data?.length === 0 && <Empty>Kein Webhook.</Empty>}
      {hooks.data && hooks.data.length > 0 && (
        <ul>
          {hooks.data.map((w) => (
            <Row key={w.name} service={service} w={w} />
          ))}
        </ul>
      )}
    </Card>
  );
}

export function Webhooks() {
  return (
    <Page
      title="Webhooks"
      lead="Wer die Ereignisse bekommt, ob sie ankommen, und was zuletzt zugestellt wurde. Jeder Dienst stellt seine eigenen zu."
    >
      {SERVICES.map((s) => (
        <ServiceCard key={s.service} {...s} />
      ))}
    </Page>
  );
}
