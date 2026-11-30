import { useQuery } from "@tanstack/react-query";
import { Link, Outlet, useNavigate, useRouterState, useSearch } from "@tanstack/react-router";
import { useEffect, useRef, useState } from "react";
import { ApiError, billd, ok } from "../api/client";
import type { Clock } from "../api/types";
import { date } from "../lib/format";

const groups = [
  {
    name: "Arbeitsplatz",
    links: [
      ["/", "Eingang"],
      ["/konten", "Konten"],
      ["/stoerungen", "Störungsfälle"],
      ["/terminfaelle", "Terminfälle"],
      ["/vorschlaege", "Vorschläge"],
    ],
  },
  {
    name: "Abrechnung",
    links: [
      ["/zahlungen", "Zahlungen"],
      ["/preisbuch", "Preisbuch"],
      ["/nutzung", "Gesprächsimporte"],
      ["/mobilfunk", "Mobilfunk"],
      ["/online-abrechnung", "Online-Abrechnung"],
    ],
  },
  {
    name: "Betrieb",
    links: [
      ["/netz", "Netz"],
      ["/umstieg", "Umstieg"],
      ["/webhooks", "Webhooks"],
      ["/zeitreise", "Zeitreise"],
    ],
  },
] as const;

/** The business date: billd's clock, which decides what is billed. */
function DatePill() {
  const clock = useQuery({
    queryKey: ["clock", "billd"],
    queryFn: () => ok<Clock>("billd", billd.GET("/clock")),
    retry: false,
  });
  if (clock.isError) {
    const missing = clock.error instanceof ApiError && clock.error.status === 404;
    return <span className="desk-clock">{missing ? "Keine Testuhr" : "Uhr nicht abrufbar"}</span>;
  }
  if (!clock.data) return null;
  return (
    <Link to="/zeitreise" className="desk-clock desk-test-clock" title="Testuhr — zur Zeitreise">
      Testuhr {date(clock.data.today)}
    </Link>
  );
}

/** Global customer lookup. Keep plain typing and modal shortcuts local. */
function Search({ live }: { live: boolean }) {
  const ref = useRef<HTMLInputElement>(null);
  const [draft, setDraft] = useState("");
  const query = useSearch({ strict: false, select: (search) => search.q ?? "" });
  const value = live ? query : draft;
  const canSubmit = !live && draft.trim().length > 0;
  const navigate = useNavigate();
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('[role="dialog"]')) return;
      if (e.key.toLowerCase() === "k" && (e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        ref.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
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
        <input
          id="desk-search"
          ref={ref}
          value={value}
          onChange={(e) => {
            const q = e.target.value;
            if (live) void navigate({ to: "/konten", search: { q }, replace: true });
            else setDraft(q);
          }}
          enterKeyHint="search"
          placeholder="Kunden suchen"
          aria-keyshortcuts="Meta+K Control+K"
          className={canSubmit ? "desk-search desk-search-submit" : "desk-search"}
        />
        {canSubmit ? (
          <button className="desk-search-action" type="submit">
            Suchen
          </button>
        ) : (
          <kbd className="desk-shortcut">{navigator.platform.includes("Mac") ? "⌘ K" : "Strg K"}</kbd>
        )}
      </form>
    </search>
  );
}

export function Shell() {
  const path = useRouterState({ select: (state) => state.location.pathname });
  const [open, setOpen] = useState(false);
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
  return (
    <div className="desk-shell">
      <a href="#desk-content" className="desk-skip">
        Zum Inhalt
      </a>
      <aside
        className="desk-rail"
        onKeyDown={(event) => {
          if (open && event.key === "Escape") {
            setOpen(false);
            toggle.current?.focus();
          }
        }}
      >
        <div className="desk-brand-row">
          <Link to="/" className="desk-brand" onClick={() => setOpen(false)}>
            <span aria-hidden="true" className="desk-mark">
              ◈
            </span>
            telco <span className="desk-brand-product">Desk</span>
          </Link>
          <button
            type="button"
            className="desk-toggle"
            ref={toggle}
            aria-expanded={open}
            aria-controls="desk-nav"
            onClick={() => setOpen(!open)}
          >
            Bereiche <span aria-hidden="true" className="desk-caret" />
          </button>
        </div>
        <nav id="desk-nav" className="desk-nav" data-open={open} aria-label="Bereiche">
          {groups.map((group) => (
            <div key={group.name}>
              <p className="desk-nav-title">{group.name}</p>
              <ul aria-label={group.name}>
                {group.links.map(([to, label]) => (
                  <li key={to}>
                    <Link
                      to={to}
                      activeOptions={{ exact: to === "/", includeSearch: false }}
                      className="desk-nav-link"
                      onClick={() => {
                        if (open && path === to) {
                          setOpen(false);
                          document.getElementById("desk-content")?.focus();
                        }
                      }}
                    >
                      {label}
                    </Link>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </nav>
      </aside>
      <div className="min-w-0">
        <header className="desk-tools">
          <div className="desk-tools-inner">
            <Search live={path === "/konten"} />
            <DatePill />
          </div>
        </header>
        <Outlet />
      </div>
    </div>
  );
}
