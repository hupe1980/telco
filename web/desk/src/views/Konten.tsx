import { useInfiniteQuery } from "@tanstack/react-query";
import { Link, useSearch } from "@tanstack/react-router";
import { useEffect, useState } from "react";
import { contractd, ok } from "../api/client";
import type { CustomerPage } from "../api/types";
import { action, Badge, Button, Card, Empty, Loading, Page, Problem } from "../ui/bits";
import { names } from "../ui/names";

/** Start querying after two characters. */
export const MIN_QUERY = 2;

function CustomerResult({ customer }: { customer: CustomerPage["items"][number] }) {
  const identity = (
    <span className="grid min-w-0">
      <span className="font-semibold">{customer.name || "Gelöschter Kunde"}</span>
      <span className="text-body text-text-2">
        {customer.city} · {customer.consumer ? "Verbraucher" : "Geschäftskunde"}
      </span>
    </span>
  );
  const row = "flex flex-wrap items-center justify-between gap-2 px-2 py-3";
  const number = "rounded-control border border-separator px-3 py-1 num text-body";
  const [account] = customer.accounts;
  if (account && customer.accounts.length === 1) {
    return (
      <li>
        <Link
          to="/konten/$account"
          params={{ account: account.id }}
          className={`${row} group rounded-control hover:bg-fill focus-visible:bg-fill`}
        >
          {identity}
          <span className={`${number} text-accent group-hover:border-accent`}>
            {account.number} <span aria-hidden="true">→</span>
          </span>
        </Link>
      </li>
    );
  }
  return (
    <li className={row}>
      {identity}
      <div className="flex flex-wrap gap-2">
        {customer.accounts.length === 0 && <Badge>kein Kundenkonto</Badge>}
        {customer.accounts.map((account) => (
          <Link
            key={account.id}
            to="/konten/$account"
            params={{ account: account.id }}
            aria-label={names.account(customer.name, account.number)}
            className={`${number} text-accent hover:border-accent`}
          >
            {account.number} <span aria-hidden="true">→</span>
          </Link>
        ))}
      </div>
    </li>
  );
}

export function Konten() {
  const { q = "" } = useSearch({ from: "/konten" });
  const query = q.trim();
  const [settled, setSettled] = useState(query);
  useEffect(() => {
    const timer = window.setTimeout(() => setSettled(query), 200);
    return () => window.clearTimeout(timer);
  }, [query]);
  const length = Array.from(query).length;
  const found = useInfiniteQuery({
    queryKey: ["customers", query],
    enabled: query === settled && length >= MIN_QUERY && length <= 100,
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam, signal }) => {
      const request = contractd.GET("/customers", {
        params: { query: { q: query, after: pageParam } },
        signal,
      });
      return ok<CustomerPage>("contractd", request);
    },
    getNextPageParam: (page) => page.next ?? undefined,
  });
  const customers = found.data?.pages.flatMap((page) => page.items) ?? [];
  return (
    <Page
      title="Konten"
      lead="Nach Namen oder Kundennummer suchen."
      actions={
        <Link to="/neukunde" className={action.primary}>
          Neukunde
        </Link>
      }
    >
      {length < MIN_QUERY ? (
        <Empty>Ab zwei Zeichen wird gesucht.</Empty>
      ) : length > 100 ? (
        <Empty>Bitte höchstens 100 Zeichen eingeben.</Empty>
      ) : found.isPending ? (
        <Loading what="Die Suche" />
      ) : found.isError && !found.data ? (
        <Problem error={found.error} />
      ) : customers.length === 0 ? (
        <Empty>Niemand passt zu „{query}“.</Empty>
      ) : (
        <Card title={`${customers.length} Treffer${found.hasNextPage ? " angezeigt" : ""}`}>
          <ul className="divide-y divide-separator">
            {customers.map((customer) => (
              <CustomerResult key={customer.id} customer={customer} />
            ))}
          </ul>
          {found.isError && <Problem error={found.error} />}
          {found.hasNextPage && (
            <Button isDisabled={found.isFetching} onPress={() => void found.fetchNextPage()}>
              {found.isFetchingNextPage ? "Wird geladen …" : "Weitere Treffer laden"}
            </Button>
          )}
        </Card>
      )}
    </Page>
  );
}
