# telco-service

The private scaffold the telco services share (not published). Each service selects the modules it needs.

- `auth`, `problem`, `extract` — bearer tokens compared in constant time, RFC 9457 problems
  that never echo personal data, strict JSON bodies;
- `clock` — the injected business date, and the only place that reads the wall clock;
- `config` — every variable checked at start, all findings at once, no secret printed;
  two credentials for the same caller may overlap during rotation if role and event scope agree;
- `db` — one schema and role pair per service; the runtime role gets DML on its own
  schema only and never changes history;
- `facts`, `feed` — a fact and its event in one transaction (the outbox), the
  CloudEvents feed and the event catalogue;
- `webhook`, `delivery`, `inbox` — Standard Webhooks signing and verification, ordered
  delivery with a cursor and back-off, an inbox that takes each event once;
- `mcp`, `slots` — stateless MCP at `/mcp`, bounded typesetting.

To embed telco, use the published crates `telco-core`, `telco-events` and `telco-render`.
