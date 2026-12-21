import { useQuery } from "@tanstack/react-query";
import { Link, Outlet, useNavigate, useRouterState, useSearch } from "@tanstack/react-router";
import { type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { ApiError, billd, ok } from "../api/client";
import type { Clock } from "../api/types";
import { Icon } from "../design/Icon";
import { date } from "../lib/format";
import { groups } from "./areas";
import { names } from "./names";
import { commandKey, Palette } from "./Palette";

/** The business date: billd's clock, which decides what is billed. */
function DatePill() {
  const clock = useQuery({
    queryKey: ["clock", "billd"],
    queryFn: () => ok<Clock>("billd", billd.GET("/clock")),
    retry: false,
  });
  if (clock.isError) {
    const missing = clock.error instanceof ApiError && clock.error.status === 404;
    return (
      <span className="shrink-0 text-callout text-text-2">
        {missing ? "Keine Testuhr" : "Uhr nicht abrufbar"}
      </span>
    );
  }
  if (!clock.data) return null;
  return (
    <Link
      to="/zeitreise"
      className="flex shrink-0 items-center gap-1.5 text-callout font-semibold text-accent"
    >
      <Icon name="clock" size={14} />
      Testuhr {date(clock.data.today)}
    </Link>
  );
}

/** Global customer lookup, live on the accounts page. */
function Search({
  live,
  input,
  onPalette,
}: {
  live: boolean;
  input: RefObject<HTMLInputElement | null>;
  onPalette: () => void;
}) {
  const [draft, setDraft] = useState("");
  const query = useSearch({ strict: false, select: (search) => search.q ?? "" });
  const value = live ? query : draft;
  const canSubmit = !live && draft.trim().length > 0;
  const navigate = useNavigate();
  return (
    <search className="relative w-full max-w-sm min-w-0">
      <form
        className="relative"
        onSubmit={(e) => {
          e.preventDefault();
          void navigate({ to: "/konten", search: { q: value.trim() } });
        }}
      >
        <label htmlFor="desk-search" className="sr-only">
          Kunden suchen
        </label>
        <Icon name="search" className="pointer-events-none absolute top-2 left-2.5 text-text-2" />
        <input
          id="desk-search"
          ref={input}
          value={value}
          onChange={(e) => {
            const q = e.target.value;
            if (live) void navigate({ to: "/konten", search: { q }, replace: true });
            else setDraft(q);
          }}
          enterKeyHint="search"
          placeholder="Kunden suchen"
          aria-keyshortcuts="/"
          className="h-8 w-full rounded-control border border-control-edge bg-surface-raised pr-18 pl-8"
        />
        {canSubmit ? (
          <button
            className="absolute inset-y-1 right-1 rounded-control bg-accent px-2 text-callout font-semibold text-text-on-accent"
            type="submit"
          >
            Suchen
          </button>
        ) : (
          <button
            type="button"
            onClick={onPalette}
            className="absolute inset-y-1 right-1 rounded-control px-2 text-callout text-text-2 hover:bg-fill max-md:hidden"
          >
            <span className="sr-only">Befehle </span>
            <kbd className="font-sans">{commandKey()}</kbd>
          </button>
        )}
      </form>
    </search>
  );
}

export function Shell() {
  const path = useRouterState({ select: (state) => state.location.pathname });
  const [open, setOpen] = useState(false);
  const [palette, setPalette] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const focusSearch = useCallback(() => search.current?.focus(), []);
  const toggle = useRef<HTMLButtonElement>(null);
  const previousPath = useRef(path);
  useEffect(() => {
    if (previousPath.current !== path) {
      previousPath.current = path;
      setOpen(false);
      if (path === "/konten") document.getElementById("desk-search")?.focus();
      else if (!document.activeElement?.matches("input, textarea, select"))
        document.getElementById("desk-content")?.focus({ preventScroll: true });
    }
  }, [path]);
  const here = groups.find((g) => g.areas.some((a) => (a.to === "/" ? path === "/" : path.startsWith(a.to))));
  return (
    <div className="min-h-dvh items-start md:grid md:shell-rail">
      <a
        href="#desk-content"
        className="fixed top-2 left-2 z-60 -translate-y-20 rounded-control bg-surface-raised px-4 py-2 focus:translate-y-0"
      >
        Zum Inhalt
      </a>
      <aside
        data-chrome
        className="border-separator bg-sidebar px-3 py-2 max-md:border-b md:sticky md:top-0 md:flex md:h-dvh md:flex-col md:overflow-y-auto md:border-r md:py-4"
        onKeyDown={(event) => {
          if (open && event.key === "Escape") {
            setOpen(false);
            toggle.current?.focus();
          }
        }}
      >
        <div className="flex items-center justify-between">
          <Link
            to="/"
            className="flex items-center gap-1.5 rounded-control px-2.5 py-1 text-title2 font-semibold"
            onClick={() => setOpen(false)}
          >
            telco <span className="font-normal text-text-2">Desk</span>
          </Link>
          <button
            type="button"
            className="flex min-h-9 items-center gap-2 rounded-control border border-control-edge px-3 md:hidden"
            ref={toggle}
            aria-expanded={open}
            aria-controls="desk-nav"
            onClick={() => setOpen(!open)}
          >
            <Icon name={open ? "close" : "menu"} />
            Bereiche
          </button>
        </div>
        <nav
          id="desk-nav"
          aria-label={names.areas}
          className={`py-2 md:block ${open ? "" : "max-md:hidden"}`}
        >
          {groups.map((group) => (
            <div key={group.name} className="mt-3 first:mt-0">
              <p id={`nav-${group.name}`} className="px-2.5 pb-1 text-caption font-semibold text-text-2">
                {group.name}
              </p>
              <ul aria-labelledby={`nav-${group.name}`}>
                {group.areas.map((area) => (
                  <li key={area.to}>
                    <Link
                      to={area.to}
                      activeOptions={{ exact: area.to === "/", includeSearch: false }}
                      aria-keyshortcuts={`g ${area.key}`}
                      className="flex min-h-9 items-center gap-2.5 rounded-control px-2.5 hover:bg-fill md:min-h-8"
                      activeProps={{ className: "bg-fill-strong font-semibold" }}
                      onClick={() => {
                        if (open && path === area.to) {
                          setOpen(false);
                          document.getElementById("desk-content")?.focus();
                        }
                      }}
                    >
                      <Icon name={area.icon} className="shrink-0 text-text-2" />
                      {area.label}
                    </Link>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </nav>
        <Palette isOpen={palette} onOpenChange={setPalette} onSearch={focusSearch} />
      </aside>
      <div className="min-w-0">
        <header data-chrome className="material sticky top-0 z-30 border-b border-separator">
          <div className="mx-auto flex h-(--topbar) max-w-6xl items-center justify-between gap-3 px-4 sm:px-(--page-gutter) lg:px-(--page-gutter-wide)">
            <span className="shrink-0 text-text-2 max-lg:hidden">{here?.name}</span>
            <Search live={path === "/konten"} input={search} onPalette={() => setPalette(true)} />
            <DatePill />
          </div>
        </header>
        <Outlet />
      </div>
    </div>
  );
}
