# telco-events

The CloudEvents 1.0 contract telco emits: every type under `de.telco.<aggregate>.<fact>`
with its emitter, meaning, schema URI and classification; one typed payload per type; and
envelopes built and opened through [`cloudevents-kit`](https://crates.io/crates/cloudevents-kit).
No I/O, no clock.

```sh
cargo add telco-events --features envelope
```

`contractd` emits `customer`, `billing-account`, `contract` and `subscription` types,
`billd` emits `bill` types, and `usaged` publishes voice batch completion on its feed.

```rust
use telco_events::envelope::{self, Actor, Correlation, Envelope, Required};
use telco_events::{Payload, subscription};

// A subscriber opens what a webhook delivered: refused for another type, without `time`,
// `partitionkey` or a known classification, or with data that does not fit.
let activated = subscription::Activated {
    id: uuid::Uuid::nil(),
    state: "active".into(),
};
let sent = Envelope::new(
    &Payload::of(&activated),
    "subscription/0193a4e2-7c1a-7000-8000-000000000007",
    Required {
        source: "urn:telco:contractd",
        id: "0193a4e2-7c1a-7000-8000-000000000002",
        time: time::macros::datetime!(2026-11-03 07:12 UTC),
        business_date: time::macros::date!(2026 - 11 - 03),
        correlation: Some(Correlation { correlationid: "signup-17", causationid: "req-3" }),
        actor: Some(Actor::ApiKey("shop")),
    },
)
.build()?;
let body = cloudevents_kit::json::to_vec(&sent);
let read: subscription::Activated = envelope::open_as(&body)?;
assert_eq!(read.state, "active");
# Ok::<(), Box<dyn std::error::Error>>(())
```

| Feature | Adds |
|---|---|
| (none) | `no_std`, no dependencies: `CATALOGUE`, `find`, `all`, `emitted_by`, one constant per type, `sources`, `Classification`, `Category` |
| `serde` | the typed payloads (`bill::Sealed`, …), `Payload`, `validate` |
| `envelope` | `Envelope::new` (partition key, chain and actor as required arguments; the catalogue's classification as a floor), `open`, `open_as`, `data_as` |
| `schema` | `schema(kind)`: the JSON Schema (draft 2020-12) of a type's data, as published at each event's `dataschema` |

Verify a webhook's Standard Webhooks signature with the [`standardwebhooks`](https://crates.io/crates/standardwebhooks) crate before you open it.

The contract:

- a type is never renamed or removed; a fact that changes meaning gets a new type;
- `data` only gains optional fields and carries ids, states, dates and rule ids — never
  a name, an address, a contact or an amount;
- the envelope is the same on the feed (`GET /events`) and on a webhook: de-duplicate on
  `source` and `id`; events with one `partitionkey` arrive in order;
- `source` is `urn:telco:<service>`, or `<TELCO_SOURCE>/<service>`;
- telco's own types carry `subject` and `partitionkey` (the aggregate, `bill/{id}`) and
  `dataschema` `…/schemas/events/v1/<type>.json`, the schema of `data`; an event of a
  type outside this catalogue carries its own `dataschema`;
- every event carries `dataclassification` `confidential`, `dataregulation` `GDPR` and
  `datacategory` `standard`; `correlationid`, `causationid`, `authtype` and `authid` name
  its chain, cause and actor, and are absent on events of a scheduled pass.

See [Events](https://hupe1980.github.io/telco/docs/events/).
