import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { components } from "../api/accountingd.gen";
import { ApiError, accountingd, ok } from "../api/client";
import { date, eur } from "../lib/format";
import { Card, Loading, Page, Problem } from "../ui/bits";

type Schema = components["schemas"];
const reasons = {
  matched: "Zugeordnet",
  "prepaid-reference": "Prepaid-Zahlung zur Zuordnung",
  "unknown-reference": "Rechnung zur Referenz unbekannt",
  "no-unique-reference": "Eindeutige RF-Referenz fehlt",
  "amount-exceeds-due": "Betrag übersteigt die offene Forderung",
};

function Receipts({ rows }: { rows: Schema["Receipt"][] }) {
  return (
    <ul className="divide-y divide-line">
      {rows.map((row) => (
        <li key={row.bank_ref} className="py-2 text-sm">
          <strong>{eur(row.amount)}</strong> · {date(row.booked_on)} · {reasons[row.reason]}
          <div className="break-all font-mono text-xs text-muted">{row.bank_ref}</div>
          {row.id && (
            <div className="break-all text-xs">
              Beleg-ID: <code>{row.id}</code>
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

export function PaymentSettlement({ id }: { id: string }) {
  const result = useQuery({
    queryKey: ["settlement", id],
    queryFn: () =>
      ok<Schema["Settlement"]>(
        "accountingd",
        accountingd.GET("/settlements/{id}", { params: { path: { id } } }),
      ),
    retry: false,
  });
  return (
    <Card title="Zahlungsstand">
      {result.error instanceof ApiError && result.error.status === 404 ? (
        <p>Buchung ausstehend.</p>
      ) : result.error ? (
        <Problem error={result.error} />
      ) : result.data ? (
        <>
          <dl className="grid grid-cols-2 gap-1 text-sm">
            <dt>Gezahlt</dt>
            <dd>{eur(result.data.paid)}</dd>
            <dt>Gutschriften</dt>
            <dd>{eur(result.data.credits)}</dd>
            <dt>Offen</dt>
            <dd className="font-semibold">{eur(result.data.open)}</dd>
          </dl>
          <Receipts rows={result.data.payments} />
        </>
      ) : (
        <Loading what="Zahlungsstand" />
      )}
    </Card>
  );
}

export function Zahlungen() {
  const [file, setFile] = useState<File>();
  const cache = useQueryClient();
  const review = useInfiniteQuery({
    queryKey: ["payment-review"],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      ok<Schema["ReviewPage"]>(
        "accountingd",
        accountingd.GET("/payment-review", { params: { query: { before: pageParam } } }),
      ),
    getNextPageParam: (page) => page.next ?? undefined,
  });
  const upload = useMutation({
    mutationFn: async (input: File) =>
      ok<Schema["Import"]>(
        "accountingd",
        accountingd.POST("/bank-imports", {
          body: await input.text(),
          bodySerializer: (xml) => xml,
          headers: { "Content-Type": "application/xml" },
        }),
      ),
    onSuccess: async () => {
      await Promise.all(
        [["payment-review"], ["settlement"], ["balance"]].map((queryKey) =>
          cache.invalidateQueries({ queryKey }),
        ),
      );
    },
  });
  return (
    <Page title="Zahlungen" lead="Gebuchte Zahlungseingänge mit offenen Rechnungen abgleichen.">
      <div className="grid gap-4">
        <Card title="Bankdatei importieren">
          <form
            className="grid grid-cols-1 justify-items-start gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              if (file) upload.mutate(file);
            }}
          >
            <label htmlFor="bank-file">
              Kontoauszug (camt.053) oder Buchungsanzeige (camt.054), bis 2 MiB
            </label>
            <input
              id="bank-file"
              className="w-full min-w-0 text-sm file:mr-2 file:rounded-lg file:border file:border-line file:bg-soft file:px-3 file:py-2"
              type="file"
              accept=".xml,application/xml,text/xml"
              onChange={(e) => {
                setFile(e.target.files?.[0]);
                upload.reset();
              }}
            />
            {file && file.size > 2097152 && <p role="alert">Die Bankdatei ist zu groß.</p>}
            <button
              type="submit"
              className="rounded-full bg-accent px-4 py-2 text-paper disabled:opacity-50"
              disabled={!file || file.size > 2097152 || upload.isPending}
            >
              {upload.isPending ? "Wird abgeglichen …" : "Zahlungen abgleichen"}
            </button>
          </form>
          {upload.error && <Problem error={upload.error} />}
          {upload.data && (
            <p role="status">
              Zugeordnet: {upload.data.matched} · Zu klären: {upload.data.review} · Bereits importiert:{" "}
              {upload.data.duplicates} · Übersprungen: {upload.data.skipped}
            </p>
          )}
        </Card>
        <Card title="Zu klären">
          {review.error ? (
            <Problem error={review.error} />
          ) : review.data ? (
            review.data.pages[0]?.items.length ? (
              <>
                <Receipts rows={review.data.pages.flatMap((page) => page.items)} />
                {review.hasNextPage && (
                  <button
                    type="button"
                    disabled={review.isFetchingNextPage}
                    onClick={() => void review.fetchNextPage()}
                    className="rounded-full border border-line px-4 py-2"
                  >
                    Weitere Eingänge laden
                  </button>
                )}
              </>
            ) : (
              <p>Alle Zahlungseingänge sind zugeordnet.</p>
            )
          ) : (
            <Loading what="Zahlungseingänge" />
          )}
        </Card>
      </div>
    </Page>
  );
}
