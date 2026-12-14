import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useParams } from "@tanstack/react-router";
import { useState } from "react";
import { billd, ok, text } from "../api/client";
import type { Bill } from "../api/types";
import { date, eur, month } from "../lib/format";
import { Badge, Button, Card, Field, Loading, Page, Problem, Sheet } from "../ui/bits";
import { BillComparison } from "./BillComparison";
import { BillLines } from "./BillLines";
import { PaymentSettlement } from "./Zahlungen";

/**
 * The bill as billd serves it, in a frame that runs nothing: no scripts, no same origin,
 * so the page cannot reach the Desk or the edge.
 */
export function BillFrame({ html, title }: { html: string; title: string }) {
  return (
    <iframe
      title={title}
      sandbox=""
      srcDoc={html}
      className="h-[80vh] min-h-[32rem] w-full rounded-2xl border border-line bg-white"
    />
  );
}

function Storno({ bill }: { bill: Bill }) {
  const [open, setOpen] = useState(false);
  const [reason, setReason] = useState("");
  const navigate = useNavigate();
  const qc = useQueryClient();
  const credit = useMutation({
    mutationFn: () =>
      ok<Bill>(
        "billd",
        billd.POST("/bills/{id}/credit-note", { params: { path: { id: bill.id } }, body: { reason } }),
      ),
    onSuccess: (note) => {
      setOpen(false);
      void qc.invalidateQueries();
      void navigate({ to: "/rechnungen/$bill", params: { bill: note.id } });
    },
  });
  return (
    <>
      <Button variant="danger" onPress={() => setOpen(true)}>
        Stornieren
      </Button>
      <Sheet isOpen={open} onOpenChange={setOpen} title={`${bill.number} stornieren`}>
        <p className="text-sm text-muted">
          Erstellt eine Stornorechnung über {eur(`-${bill.gross}`)}, die diese Rechnung nennt. Die Rechnung
          selbst bleibt, wie sie ist.
        </p>
        <Field label="Grund (steht auf der Stornorechnung)" value={reason} onChange={setReason} autoFocus />
        {credit.isError && <Problem error={credit.error} />}
        <div className="flex justify-end gap-2">
          <Button onPress={() => setOpen(false)}>Abbrechen</Button>
          <Button
            variant="danger"
            isDisabled={reason.trim() === "" || credit.isPending}
            onPress={() => credit.mutate()}
          >
            Stornorechnung erstellen
          </Button>
        </div>
      </Sheet>
    </>
  );
}

export function Rechnung() {
  const { bill: id } = useParams({ from: "/rechnungen/$bill" });
  const bill = useQuery({
    queryKey: ["bill", id],
    queryFn: () => ok<Bill>("billd", billd.GET("/bills/{id}", { params: { path: { id } } })),
  });
  const html = useQuery({ queryKey: ["bill-html", id], queryFn: () => text("billd", `/bills/${id}/html`) });
  const notes = useQuery({
    queryKey: ["bills", bill.data?.billing_account_id],
    enabled: Boolean(bill.data) && bill.data?.kind !== "credit-note",
    queryFn: () =>
      ok<Bill[]>(
        "billd",
        billd.GET("/billing-accounts/{id}/bills", {
          params: { path: { id: bill.data?.billing_account_id ?? "" } },
        }),
      ),
  });
  if (bill.isError)
    return (
      <Page title="Rechnung">
        <Problem error={bill.error} />
      </Page>
    );
  if (!bill.data)
    return (
      <Page title="Rechnung">
        <Loading what="Die Rechnung" />
      </Page>
    );
  const b = bill.data;
  const cancelledBy = notes.data?.find((n) => n.cites === b.id);
  const usageMonths = new Map(
    b.content.charges
      ?.filter((line) => line.kind === "usage")
      .map((line) => [`${line.subscription}/${line.month}`, line]),
  );
  const xml = b.content.document?.recipient?.buyer_reference ? "XRechnung" : "ZUGFeRD-XML";
  return (
    <Page
      title={b.number}
      lead={
        <>
          <Link
            to="/konten/$account"
            params={{ account: b.billing_account_id }}
            className="font-medium text-accent underline underline-offset-4"
          >
            Zum Konto
          </Link>
          {" · "}
          {b.kind === "credit-note" ? "Stornorechnung" : b.kind === "final" ? "Schlussrechnung" : "Rechnung"}{" "}
          für {month(b.period)}
        </>
      }
      actions={
        <div className="flex flex-wrap items-start gap-2">
          <a
            className="rounded-full bg-accent px-4 py-1.5 text-sm font-medium text-paper hover:opacity-90"
            href={`/api/billd/bills/${b.id}/pdf`}
            download
          >
            PDF herunterladen
          </a>
          <details className="min-w-0 rounded-2xl border border-line bg-raise text-sm">
            <summary className="cursor-pointer rounded-2xl px-4 py-1.5 font-medium hover:bg-soft">
              Weitere Aktionen
            </summary>
            <div className="grid gap-3 border-t border-line p-3">
              <a className="text-accent underline" href={`/api/billd/bills/${b.id}/xml`} download>
                {xml}
              </a>
              <a
                className="text-accent underline"
                href={`/api/billd/tmf-api/customerBillManagement/v5/customerBill/${b.id}`}
                download={`${b.number}.tmf.json`}
              >
                TMF-Rechnungsdaten (JSON)
              </a>
              {b.kind !== "credit-note" && (
                <a
                  className="text-accent underline"
                  href={`/api/billd/bill-replays/${b.id}`}
                  download={`${b.number}.replay.json`}
                >
                  Tarifprüffall (JSON)
                </a>
              )}
              {b.kind !== "credit-note" && (
                <div className="border-t border-line pt-2">
                  {notes.isPending ? (
                    <Loading what="Der Stornostatus" />
                  ) : notes.isError ? (
                    <>
                      <Problem error={notes.error} />
                      <Button onPress={() => void notes.refetch()}>Stornostatus erneut prüfen</Button>
                    </>
                  ) : cancelledBy ? (
                    <Link
                      to="/rechnungen/$bill"
                      params={{ bill: cancelledBy.id }}
                      className="text-accent underline"
                    >
                      Stornorechnung {cancelledBy.number}
                    </Link>
                  ) : (
                    <Storno bill={b} />
                  )}
                </div>
              )}
            </div>
          </details>
        </div>
      }
    >
      <div className="grid gap-4 lg:grid-cols-[1fr_18rem]">
        <div className="order-2 grid content-start gap-4 lg:order-1">
          {b.kind !== "credit-note" && <BillLines key={id} id={id} />}
          {html.isError ? (
            <Problem error={html.error} />
          ) : html.data ? (
            <BillFrame html={html.data} title={`Rechnung ${b.number}`} />
          ) : (
            <Loading what="Die Rechnungsseite" />
          )}
        </div>
        <div className="order-1 grid content-start gap-4 lg:order-2">
          {b.kind !== "credit-note" && <PaymentSettlement id={b.id} />}
          {b.kind !== "credit-note" && !cancelledBy && <BillComparison key={id} id={id} />}
          <Card title="Fakten">
            <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
              <dt className="text-muted">Erstellt</dt>
              <dd>{date(b.sealed_on)}</dd>
              <dt className="text-muted">Netto</dt>
              <dd className="text-right tabular-nums">{eur(b.net)}</dd>
              <dt className="text-muted">USt.</dt>
              <dd className="text-right tabular-nums">{eur(b.vat)}</dd>
              <dt className="font-medium">Brutto</dt>
              <dd className="text-right font-semibold tabular-nums">{eur(b.gross)}</dd>
            </dl>
            <p
              className="mt-3 break-all font-mono text-xs text-muted"
              title="SHA-256 des versiegelten Inhalts"
            >
              {b.sha256}
            </p>
          </Card>
          {usageMonths.size > 0 && (
            <Card title="Verbrauchsnachweise">
              <ul className="space-y-2">
                {Array.from(usageMonths, ([key, line]) => (
                  <li key={key}>
                    <Link
                      className="block break-all text-sm text-accent underline"
                      to="/anschluesse/$subscription/nutzung"
                      params={{ subscription: line.subscription }}
                      search={{ monat: line.month }}
                    >
                      {month(line.month)} · Anschluss {line.subscription}
                    </Link>
                  </li>
                ))}
              </ul>
            </Card>
          )}
          {b.reason && (
            <Card tone="warn" title="Storniert, weil">
              <p className="text-sm">{b.reason}</p>
            </Card>
          )}
          {b.cites && (
            <Card>
              <Link
                to="/rechnungen/$bill"
                params={{ bill: b.cites }}
                className="text-sm text-accent hover:underline"
              >
                ← zur stornierten Rechnung
              </Link>
            </Card>
          )}
          {cancelledBy && (
            <Card tone="warn">
              <p className="text-sm">
                <Badge tone="warn">storniert</Badge>{" "}
                <Link
                  to="/rechnungen/$bill"
                  params={{ bill: cancelledBy.id }}
                  className="font-mono text-accent hover:underline"
                >
                  {cancelledBy.number}
                </Link>
              </p>
            </Card>
          )}
        </div>
      </div>
    </Page>
  );
}
