# telco-service

Build a service that speaks telco's contract on [axum](https://crates.io/crates/axum) and
PostgreSQL. telco's own daemons are thin shells over it; nothing here knows a contract
or a bill.

```sh
cargo add telco-service
```

| Module | What it gives a service |
|---|---|
| `auth`, `config` | API keys with a role and an event scope, compared in constant time; every variable checked at start, all gaps at once, no secret printed |
| `problem`, `extract` | RFC 9457 problems with a stable `code` and a JSON pointer; strict JSON bodies and queries |
| `clock` | the injected business date: tests set it, nothing else reads the wall clock |
| `db` | one schema and an owner/runtime role pair per service; history tables the runtime role cannot change |
| `facts`, `feed` | a fact and its CloudEvent in one transaction (the outbox), a cursor feed with [Subscriptions API](https://github.com/cloudevents/spec/blob/main/subscriptions/spec.md#324-filters) filters, the `/event-types` catalogue |
| `webhook`, `webhooks`, `delivery`, `inbox` | [Standard Webhooks](https://www.standardwebhooks.com/) signing and verification, self-service webhooks, ordered delivery with back-off, an inbox that takes each event once |
| `provenance`, `source` | `correlationid`, `causationid`, `authtype` and `authid` on every event; the tenant's `source` |
| `ops`, `telemetry` | `/livez`, `/readyz` and OpenMetrics `/metrics` on a separate port; `RUST_LOG` and `LOG_FORMAT=json` |
| `mcp` | stateless MCP at `/mcp` |

## A service in one file

[`examples/notice.rs`](examples/notice.rs) publishes service notices as
`de.example.notice.published`: its own table, the event in the same transaction, a feed,
a signed webhook to one subscriber, a key, probes and metrics.

```sh
NOTICE_DATABASE_URL=postgres://notice_owner:…@127.0.0.1/notices \
NOTICE_API_KEY=… NOTICE_SUBSCRIBER_URL=https://crm.example/hooks \
NOTICE_SUBSCRIBER_SECRET=whsec_… cargo run -p telco-service --example notice
```

Guide: [Build a service](https://hupe1980.github.io/telco/docs/build-a-service/).
The event catalogue and payloads are [`telco-events`](https://crates.io/crates/telco-events);
rating and contract law are [`telco-core`](https://crates.io/crates/telco-core).

## License

MIT or Apache-2.0.
