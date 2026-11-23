import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate, useSearch } from "@tanstack/react-router";
import { contractd, ok } from "../api/client";
import type { Found } from "../api/types";
import { Badge, Card, Empty, Loading, Page, Problem } from "../ui/bits";

/** Search waits for two characters: one is no question, it is a list of everybody. */
export const MIN_QUERY = 2;

export function Konten() {
  const { q = "" } = useSearch({ from: "/konten" });
  const navigate = useNavigate();
  const query = q.trim();
  const found = useQuery({
    queryKey: ["customers", query],
    queryFn: () => ok<Found[]>("contractd", contractd.GET("/customers", { params: { query: { q: query } } })),
    enabled: query.length >= MIN_QUERY,
  });
  return (
    <Page
      title="Konten"
      lead="Nach Namen oder Kundennummer suchen."
      actions={
        <Link
          to="/neukunde"
          className="rounded-full bg-accent px-4 py-1.5 text-sm font-medium text-paper hover:opacity-90"
        >
          Neukunde
        </Link>
      }
    >
      <Card>
        <label htmlFor="konten-q" className="text-sm text-muted">
          Name oder KD-Nummer
        </label>
        <input
          id="konten-q"
          // biome-ignore lint/a11y/noAutofocus: the page exists to type into this field
          autoFocus
          value={q}
          onChange={(e) => void navigate({ to: "/konten", search: { q: e.target.value }, replace: true })}
          placeholder="z. B. Mustermann oder KD-000001"
          className="mt-1 w-full rounded-lg border border-line bg-raise px-3 py-2 text-lg outline-none focus:border-accent"
        />
      </Card>
      {query.length < MIN_QUERY ? (
        <Empty>Ab zwei Zeichen wird gesucht.</Empty>
      ) : found.isPending ? (
        <Loading what="Die Suche" />
      ) : found.isError ? (
        <Problem error={found.error} />
      ) : found.data.length === 0 ? (
        <Empty>Niemand passt zu „{query}".</Empty>
      ) : (
        <Card title={`${found.data.length} ${found.data.length === 1 ? "Treffer" : "Treffer"}`}>
          <ul className="divide-y divide-line">
            {found.data.map((c) => (
              <li key={c.id} className="flex flex-wrap items-center justify-between gap-2 py-3">
                <div>
                  <p className="font-medium">{c.name}</p>
                  <p className="text-sm text-muted">
                    {c.city} · {c.consumer ? "Verbraucher" : "Geschäftskunde"}
                  </p>
                </div>
                <div className="flex flex-wrap gap-2">
                  {c.accounts.length === 0 && <Badge>kein Kundenkonto</Badge>}
                  {c.accounts.map((a) => (
                    <Link
                      key={a.id}
                      to="/konten/$account"
                      params={{ account: a.id }}
                      className="rounded-full border border-line px-3 py-1 font-mono text-sm hover:border-accent hover:text-accent"
                    >
                      {a.number} →
                    </Link>
                  ))}
                </div>
              </li>
            ))}
          </ul>
        </Card>
      )}
    </Page>
  );
}
