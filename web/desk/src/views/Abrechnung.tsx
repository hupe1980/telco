import { useQuery } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import { billd, ok } from "../api/client";
import type { Bill } from "../api/types";
import { date, eur, month } from "../lib/format";
import { action, Card, Loading, Page, Problem } from "../ui/bits";
import { BillComparison } from "./BillComparison";
import { BillLines } from "./BillLines";
import { HandoffCard } from "./Uebergabe";

/** One closed month: every line with its reason, and where its handover stands. */
export function Abrechnung() {
  const { bill: id } = useParams({ from: "/abrechnungen/$bill" });
  const bill = useQuery({
    queryKey: ["bill", id],
    queryFn: () => ok<Bill>("billd", billd.GET("/bills/{id}", { params: { path: { id } } })),
  });
  if (!bill.data)
    return (
      <Page title="Abrechnung">
        {bill.isError ? <Problem error={bill.error} /> : <Loading what="Die Abrechnung" />}
      </Page>
    );
  const b = bill.data;
  const usageMonths = new Map(
    b.content.charges
      ?.filter((line) => line.kind === "usage")
      .map((line) => [`${line.subscription}/${line.month}`, line]),
  );
  return (
    <Page
      title={b.number}
      lead={
        <>
          <Link
            to="/konten/$account"
            params={{ account: b.billing_account_id }}
            className="font-semibold text-accent underline underline-offset-4"
          >
            Zum Konto
          </Link>
          {" · "}
          {b.kind === "final" ? "Schlussabrechnung" : "Abrechnung"} für {month(b.period)}
        </>
      }
      actions={
        <a
          className={action.quiet}
          href={`/api/billd/bill-replays/${b.id}`}
          download={`${b.number}.replay.json`}
        >
          Tarifprüffall (JSON)
        </a>
      }
    >
      <div className="grid gap-4 lg:grid-cols-[1fr_18rem]">
        <div className="order-2 grid content-start gap-4 lg:order-1">
          <BillLines key={id} id={id} />
          <HandoffCard bill={id} />
        </div>
        <div className="order-1 grid content-start gap-4 lg:order-2">
          <BillComparison key={id} id={id} />
          <Card title="Fakten">
            <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-body">
              <dt className="text-text-2">Abgerechnet</dt>
              <dd className="text-right">{date(b.sealed_on)}</dd>
              <dt className="text-text-2">Netto</dt>
              <dd className="text-right tabular-nums">{eur(b.net)}</dd>
              <dt className="text-text-2">USt.</dt>
              <dd className="text-right tabular-nums">{eur(b.vat)}</dd>
              <dt className="font-semibold">Brutto</dt>
              <dd className="text-right font-semibold tabular-nums">{eur(b.gross)}</dd>
            </dl>
            <p
              className="mt-3 break-all num text-callout text-text-2"
              title="SHA-256 des versiegelten Inhalts"
            >
              Prüfsumme (SHA-256): {b.sha256}
            </p>
          </Card>
          {usageMonths.size > 0 && (
            <Card title="Verbrauchsnachweise">
              <ul className="space-y-2">
                {Array.from(usageMonths, ([key, line]) => (
                  <li key={key}>
                    <Link
                      className="block break-all text-body text-accent underline"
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
        </div>
      </div>
    </Page>
  );
}
