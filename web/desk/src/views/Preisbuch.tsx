import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { billd, ok } from "../api/client";
import type { BookDiff, BookView, Listed, Outcome } from "../api/types";
import { eur } from "../lib/format";
import { Badge, Card, Empty, Loading, Page, Problem } from "../ui/bits";

function useBooks() {
  return useQuery({ queryKey: ["books"], queryFn: () => ok<Listed[]>("billd", billd.GET("/price-books")) });
}

export function Preisbuecher() {
  const books = useBooks();
  return (
    <Page
      title="Preisbuch"
      lead="Die geladenen Preisbücher. Jede Version ist unveränderlich; Rechnungen nennen die, nach der sie gerechnet sind."
    >
      {books.isError && <Problem error={books.error} />}
      {books.isPending && <Loading what="Die Preisbücher" />}
      {books.data?.length === 0 && <Empty>Kein Preisbuch geladen.</Empty>}
      <div className="grid min-w-0 grid-cols-1 gap-3 sm:grid-cols-2">
        {(books.data ?? []).map((b) => (
          <Link
            key={b.reference}
            to="/preisbuch/$ref"
            params={{ ref: b.reference }}
            className="min-w-0 rounded-2xl border border-line bg-paper p-4 hover:border-accent"
          >
            <p className="font-semibold">{b.id}</p>
            <p className="text-sm text-muted">
              Version {b.version} · {b.prices === "gross" ? "Bruttopreise" : "Nettopreise"}
            </p>
            <p className="mt-2 truncate font-mono text-xs text-muted">{b.hash}</p>
          </Link>
        ))}
      </div>
    </Page>
  );
}

function outcome(o: Outcome): string {
  return o.outcome === "gross" ? eur(o.amount) : o.outcome === "missing" ? "—" : o.code;
}

function Diff({ old, next }: { old: string; next: string }) {
  const diff = useQuery({
    queryKey: ["diff", old, next],
    queryFn: () =>
      ok<BookDiff>("billd", billd.GET("/price-books/diff", { params: { query: { old, new: next } } })),
  });
  if (diff.isError) return <Problem error={diff.error} />;
  if (!diff.data) return <Loading what="Der Vergleich" />;
  const d = diff.data;
  const changed = d.cases.filter((c) => c.delta !== null && Number(c.delta) !== 0);
  const up = changed.filter((c) => Number(c.delta) > 0).length;
  return (
    <div className="grid gap-3">
      <p>
        {changed.length === 0
          ? "Keine Rechnung ändert sich."
          : `${changed.length} von ${d.cases.length} Fällen ändern sich: ${up} teurer, ${changed.length - up} günstiger.`}
        {d.plans_added.length > 0 && ` Neu: ${d.plans_added.join(", ")}.`}
        {d.plans_removed.length > 0 && ` Entfällt: ${d.plans_removed.join(", ")}.`}
      </p>
      <div className="overflow-x-auto">
        <table className="w-full text-sm">
          <caption className="sr-only">Fälle mit altem und neuem Betrag</caption>
          <thead className="text-left text-xs text-muted">
            <tr>
              <th scope="col" className="py-1 font-normal">
                Fall
              </th>
              <th scope="col" className="py-1 text-right font-normal">
                alt
              </th>
              <th scope="col" className="py-1 text-right font-normal">
                neu
              </th>
              <th scope="col" className="py-1 text-right font-normal">
                Δ
              </th>
            </tr>
          </thead>
          <tbody>
            {d.cases.map((c) => {
              const delta = c.delta === null ? null : Number(c.delta);
              return (
                <tr key={`${c.name}-${c.plan}-${c.period}`} className="border-t border-line">
                  <td className="py-2">
                    {c.name}
                    <span className="block text-xs text-muted">{c.plan}</span>
                  </td>
                  <td className="py-2 text-right tabular-nums">{outcome(c.old)}</td>
                  <td className="py-2 text-right tabular-nums">{outcome(c.new)}</td>
                  <td
                    className={`py-2 text-right font-medium tabular-nums ${delta && delta > 0 ? "text-warn" : delta && delta < 0 ? "text-ok" : "text-muted"}`}
                  >
                    {delta === null ? "—" : `${delta > 0 ? "+" : ""}${eur(delta)}`}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}

export function Preisbuch() {
  const { ref } = useParams({ from: "/preisbuch/$ref" });
  const { gegen } = useSearch({ from: "/preisbuch/$ref" });
  const navigate = useNavigate();
  const books = useBooks();
  const book = useQuery({
    queryKey: ["book", ref],
    queryFn: () => ok<BookView>("billd", billd.GET("/price-books/{ref}", { params: { path: { ref } } })),
  });
  if (book.isError)
    return (
      <Page title="Preisbuch">
        <Problem error={book.error} />
      </Page>
    );
  if (!book.data)
    return (
      <Page title="Preisbuch">
        <Loading what="Das Preisbuch" />
      </Page>
    );
  const b = book.data;
  const self = books.data?.find((l) => l.reference === ref);
  const siblings = (books.data ?? []).filter((l) => self && l.id === self.id && l.reference !== ref);
  const failed = b.tests.filter((t) => !t.passed).length;
  return (
    <Page title={b.reference} lead={<span className="font-mono text-xs">{b.hash}</span>}>
      {siblings.length > 0 && (
        <Card title="Vergleichen" aside="was die neue Version mit den Rechnungen macht">
          <div className="mb-3 flex flex-wrap gap-2">
            {siblings.map((s) => (
              <button
                type="button"
                key={s.reference}
                onClick={() =>
                  void navigate({ to: "/preisbuch/$ref", params: { ref }, search: { gegen: s.reference } })
                }
                className={`rounded-full border px-3 py-1 text-sm ${gegen === s.reference ? "border-accent bg-accent-soft text-accent" : "border-line hover:border-accent"}`}
              >
                gegen {s.version}
              </button>
            ))}
          </div>
          {gegen && <Diff old={gegen} next={ref} />}
        </Card>
      )}
      <div className="grid gap-4 md:grid-cols-2">
        <Card title="Tarife" aside="regulärer Monat, brutto">
          <ul className="divide-y divide-line">
            {b.plans.map((p) => (
              <li key={p.id} className="flex items-baseline justify-between gap-3 py-2">
                <span>
                  {p.name}
                  <span className="block font-mono text-xs text-muted">{p.id}</span>
                </span>
                <span className="font-semibold tabular-nums">{eur(p.regular_month)}</span>
              </li>
            ))}
          </ul>
        </Card>
        <Card
          title="Goldene Tests"
          aside={failed === 0 ? <Badge tone="ok">alle grün</Badge> : <Badge tone="warn">{failed} rot</Badge>}
        >
          {b.tests.length === 0 && <Empty>Keine Tests — das Buch ist unbewiesen.</Empty>}
          <ul className="grid gap-1">
            {b.tests.map((t) => (
              <li key={t.name} className="text-sm">
                <span aria-hidden="true" className={t.passed ? "text-ok" : "text-warn"}>
                  {t.passed ? "✓" : "✗"}
                </span>{" "}
                {t.name}
                <span className="sr-only">{t.passed ? " bestanden" : " fehlgeschlagen"}</span>
                {t.diffs.length > 0 && (
                  <details className="pl-5">
                    <summary className="cursor-pointer text-xs text-warn">
                      {t.diffs.length} {t.diffs.length === 1 ? "Abweichung" : "Abweichungen"}
                    </summary>
                    {t.diffs.map((d) => (
                      <span key={d} className="block font-mono text-xs text-warn">
                        {d}
                      </span>
                    ))}
                  </details>
                )}
              </li>
            ))}
          </ul>
        </Card>
      </div>
    </Page>
  );
}
