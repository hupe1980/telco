+++
title = "Build a service"
description = "Write your own service on telco-service: a table, its CloudEvents in one transaction, a filtered feed, signed Standard Webhooks delivery, API keys, probes and metrics."
weight = 98

[extra]
topic = "Connect systems"
+++

`telco-service` is the crate telco's own daemons are built on. A service of yours gets
the same feed, webhooks, keys and problems, so a subscriber reads it like contractd.
The complete example is
[`examples/notice.rs`](https://github.com/hupe1980/telco/blob/main/crates/telco-service/examples/notice.rs):
it publishes service notices (planned works, an outage).

```sh
cargo add telco-service
```

## 1. Declare the event

A type outside telco's catalogue names its own JSON Schema. Its data holds ids, states
and dates; a subscriber reads names and texts from your API.

```rust
pub const PUBLISHED: feed::Declared = feed::Declared {
    name: "de.example.notice.published",
    dataschema: "https://example.com/schemas/notice/1.json",
    meaning: "A service notice was published.",
    route: "",
};
```

## 2. Own a schema

Your tables, plus the scaffold's delivery and webhook tables. `db::migrate` applies them
as the owner role and grants the runtime role DML; tables in `history` refuse `UPDATE`
and `DELETE`.

```rust
pub const SCHEMA: db::Schema = db::Schema {
    name: "notice",
    sql: &[SQL, delivery::SQL, webhooks::SQL],
    history: &["notices"],
};
```

## 3. Write the fact and its event together

`facts::emit` writes the event into the outbox inside your transaction: both commit or
neither does. The date comes from the injected clock.

```rust
let mut tx = provenance::begin(&s.pool).await?;
sqlx::query("INSERT INTO notices (id, title, starts_on, published_on) VALUES ($1, $2, $3, $4)")
    .bind(id).bind(title).bind(starts_on).bind(today)
    .execute(&mut *tx).await?;
facts::emit(&mut tx, facts::Emitted {
    declared: &PUBLISHED,
    subject: Some(format!("notice/{id}")),
    partitionkey: Some(format!("notice/{id}")),
    data: &json!({ "id": id, "starts_on": starts_on }),
    business_date: today,
}).await?;
tx.commit().await?;
```

The event carries `correlationid`, `authtype` and `authid` from the request.

## 4. Serve the feed and deliver

```rust
Router::new()
    .route("/notices", post(publish))
    .route("/events", get(events))           // feed::page: after, limit, filter
    .route_layer(middleware::from_fn_with_state(keys, require_key))
    .layer(middleware::from_fn(provenance::layer));

tokio::spawn(delivery::run(pool.clone(), hub, "notice_events"));
ops::spawn(ops::address(listen, None)?, "notice", Some(pool.clone())).await?;
```

`delivery::run` wakes on `pg_notify`, signs each event with the subscriber's
`whsec_` secret and delivers in order with back-off. A subscriber verifies with any
[Standard Webhooks](https://www.standardwebhooks.com/) library, and pulls what it missed:

```sh
curl -H "Authorization: Bearer $KEY" \
  'http://127.0.0.1:9450/events?filter=%5B%7B%22prefix%22%3A%7B%22type%22%3A%22de.example.%22%7D%7D%5D'
```

Filters are the [CloudEvents Subscriptions API](@/docs/webhooks.md#1-register) dialects.

## 5. Run it

```sh
NOTICE_DATABASE_URL=postgres://notice_owner:…@127.0.0.1/notices \
NOTICE_API_KEY=… NOTICE_SUBSCRIBER_URL=https://crm.example/hooks \
NOTICE_SUBSCRIBER_SECRET=whsec_… cargo run -p telco-service --example notice
```

| Variable | Meaning |
|---|---|
| `NOTICE_DATABASE_URL` | The owner role's URL; the example serves as the same role |
| `NOTICE_API_KEY` | The operator key, at least 16 characters |
| `NOTICE_SUBSCRIBER_URL`, `NOTICE_SUBSCRIBER_SECRET` | The one subscriber and its `whsec_` secret |
| `NOTICE_LISTEN` | Default `127.0.0.1:9450`; probes and metrics on port 9550 |

Each secret may come from a file (`NOTICE_API_KEY_FILE`, …). Without a key or a secret it
exits with code 2 and names every gap. Logs follow `RUST_LOG`; `LOG_FORMAT=json` for
structured logs.

## Test it

The crate's `testing` feature gives each test a fresh database with real role pairs. The
example's test posts a notice, reads it on the feed and verifies the signed delivery:
[`tests/notice.rs`](https://github.com/hupe1980/telco/blob/main/crates/telco-service/tests/notice.rs).
