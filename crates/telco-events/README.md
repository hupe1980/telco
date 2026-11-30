# telco-events

The CloudEvents 1.0 contract telco emits: every type under `de.telco.<aggregate>.<fact>`
with one typed payload, the envelope a subscriber reads, the catalogue with each type's
emitter and meaning, and the pattern matcher behind the feed's `types` filter. No I/O, no clock.

```sh
cargo add telco-events serde_json
```

`contractd` emits `customer`, `billing-account`, `contract` and `subscription` types
(`source: urn:telco:contractd`), `billd` emits `bill` types (`urn:telco:billd`), and
`usaged` publishes voice batch completion on its feed (`urn:telco:usaged`).

```rust
use telco_events::{CloudEvent, subscription};

let json = r#"{"specversion":"1.0","id":"0193a4e2-7c1a-7000-8000-000000000002",
  "source":"urn:telco:contractd","type":"de.telco.subscription.activated",
  "subject":"subscription/0193a4e2-7c1a-7000-8000-000000000007","time":"2026-11-03T07:12:00Z",
  "datacontenttype":"application/json","sequence":"18","businessdate":"2026-11-03",
  "data":{"id":"0193a4e2-7c1a-7000-8000-000000000007","state":"active"}}"#;
let event: CloudEvent = serde_json::from_str(json)?;
let activated: subscription::Activated = event.data()?; // refused for another type or other data
assert_eq!(activated.state, "active");
# Ok::<(), Box<dyn std::error::Error>>(())
```

| Feature | Adds |
|---|---|
| `schema` | `schema(kind)`: the JSON Schema (draft 2020-12) of a type's data, as published at each event's `dataschema` |
| `webhook` | `webhook::{sign, verify, Secret}`: Standard Webhooks (HMAC-SHA256 over `id.timestamp.body`); `verify` takes your clock |

The contract:

- a type is never renamed or removed; a fact that changes meaning gets a new type;
- `data` only gains optional fields, and carries ids, states, dates and rule ids — never
  a name, an address, a contact or an amount;
- the envelope is the same on the feed (`GET /events`) and on a webhook, so a
  subscriber de-duplicates on `id` and orders by `sequence`.

See [Events](https://hupe1980.github.io/telco/docs/events/).
