import { useQuery } from "@tanstack/react-query";
import { Link, Outlet, useNavigate } from "@tanstack/react-router";
import { useEffect, useRef, useState } from "react";
import { billd, ok } from "../api/client";
import type { Clock } from "../api/types";
import { date } from "../lib/format";

const NAV = [
  { to: "/", label: "Eingang" },
  { to: "/konten", label: "Konten" },
  { to: "/preisbuch", label: "Preisbuch" },
  { to: "/zeitreise", label: "Zeitreise" },
  { to: "/webhooks", label: "Webhooks" },
] as const;

/** The business date: billd's clock, which decides what is billed. */
function DatePill() {
  const clock = useQuery({
    queryKey: ["clock", "billd"],
    queryFn: () => ok<Clock>("billd", billd.GET("/clock")),
    retry: false,
  });
  if (clock.isError)
    return <span className="rounded-full bg-soft px-3 py-1 text-xs text-muted">Systemuhr</span>;
  if (!clock.data) return null;
  return (
    <Link
      to="/zeitreise"
      className="rounded-full bg-accent-soft px-3 py-1 font-mono text-xs text-accent"
      title="Testuhr — zur Zeitreise"
    >
      Testuhr {date(clock.data.today)}
    </Link>
  );
}

/** ⌘K or / focuses the search; Enter opens the customer list for it. */
function Search() {
  const ref = useRef<HTMLInputElement>(null);
  const [q, setQ] = useState("");
  const navigate = useNavigate();
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        (e.key === "k" && (e.metaKey || e.ctrlKey)) ||
        (e.key === "/" && document.activeElement === document.body)
      ) {
        e.preventDefault();
        ref.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  return (
    <search className="relative w-full max-w-xs">
      <form
        className="relative"
        onSubmit={(e) => {
          e.preventDefault();
          void navigate({ to: "/konten", search: { q } });
        }}
      >
        <label htmlFor="desk-search" className="sr-only">
          Kunden suchen
        </label>
        <input
          id="desk-search"
          ref={ref}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          placeholder="Kunde suchen"
          className="w-full rounded-full border border-line bg-raise py-1.5 pr-10 pl-4 text-sm outline-none focus:border-accent"
        />
        <kbd className="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 font-mono text-[10px] text-muted">
          ⌘K
        </kbd>
      </form>
    </search>
  );
}

export function Shell() {
  return (
    <div className="min-h-dvh">
      <header className="sticky top-0 z-40 border-b border-line bg-paper/90 backdrop-blur">
        <div className="mx-auto flex max-w-5xl flex-wrap items-center gap-x-6 gap-y-2 px-4 py-3 sm:px-6">
          <Link to="/" className="flex items-center gap-2 font-semibold">
            <span
              aria-hidden="true"
              className="grid size-7 place-items-center rounded-lg bg-accent text-sm text-paper"
            >
              t
            </span>
            telco <span className="font-normal text-muted">Desk</span>
          </Link>
          <nav
            aria-label="Bereiche"
            className="order-3 flex w-full justify-between gap-1 overflow-x-auto sm:order-none sm:w-auto sm:justify-start"
          >
            {NAV.map((n) => (
              <Link
                key={n.to}
                to={n.to}
                activeOptions={{ exact: n.to === "/" }}
                className="rounded-full px-1.5 py-1 text-[13px] whitespace-nowrap text-muted hover:text-ink data-[status=active]:bg-soft data-[status=active]:text-ink sm:px-3 sm:text-sm"
              >
                {n.label}
              </Link>
            ))}
          </nav>
          <div className="ml-auto flex items-center gap-3">
            <Search />
            <DatePill />
          </div>
        </div>
      </header>
      <Outlet />
    </div>
  );
}
