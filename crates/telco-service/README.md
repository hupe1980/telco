# telco-service

The scaffold every telco service is built from, so contractd and billd share one
implementation of each concern and none of a contract or a bill:

- `auth`, `problem`, `extract` — bearer tokens in constant time, RFC 9457 problems that
  never echo personal data, strict JSON bodies;
- `clock` — the injected business date, and the only place that reads the wall clock;
- `config` — every variable checked at start, all findings at once, no secret printed;
- `db` — one schema and role pair per service; the runtime role gets DML on its own
  schema only and never changes history;
- `facts`, `feed` — a fact and its event in one transaction (the outbox), the
  `CloudEvents` feed and the event catalogue;
- `webhook`, `delivery`, `inbox` — Standard Webhooks signing and verification, ordered
  delivery with a cursor and back-off, an inbox that takes each event once;
- `mcp`, `slots` — stateless MCP at `/mcp`, bounded typesetting.

Unpublished: it is the services' plumbing, not an API to build on. The crates to build
on are `telco`, `telco-events` and `telco-render`.
