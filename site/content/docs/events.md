+++
title = "Billing, contract and usage events"
description = "Every CloudEvent contractd, billd and usaged emit, with its data, envelope and provenance; pull the feed or receive signed webhooks and decode in Rust."
weight = 96

[extra]
topic = "Connect systems"
+++

telco emits a CloudEvent for every contract, billing and usage fact: use contract events to update a CRM, bill events to follow closed months, and usage events to fetch completed switch receipts. Pull them from a feed or receive them as signed webhooks.

## What an event looks like

A [CloudEvents 1.0](https://github.com/cloudevents/spec) envelope, the same on the pull
feed and on a contractd or billd webhook:

```json
{
  "specversion": "1.0",
  "id": "01a1e9c2-2e01-7423-a0a3-722983ab028c",
  "source": "urn:telco:billd",
  "type": "de.telco.bill.sealed",
  "subject": "bill/01a1e9c2-2e01-7423-a0a3-722983ab028c",
  "time": "2026-10-05T06:00:01Z",
  "datacontenttype": "application/json",
  "dataschema": "https://hupe1980.github.io/telco/schemas/events/v1/de.telco.bill.sealed.json",
  "partitionkey": "bill/01a1e9c2-2e01-7423-a0a3-722983ab028c",
  "dataclassification": "confidential",
  "dataregulation": "GDPR",
  "datacategory": "standard",
  "businessdate": "2026-10-05",
  "correlationid": "01a1e9c2-2dff-7c11-8a3e-5b1f0e6d4a20",
  "causationid": "01a1e9c2-2e00-7f02-9c55-0d8e2b7a1c3f",
  "authtype": "api_key",
  "authid": "desk",
  "data": { "id": "…", "number": "UE-2026-000001", "kind": "invoice", "billing_account": "…" }
}
```

| Attribute | Meaning |
|---|---|
| `source`, `id` | De-duplicate on both. `source` is `urn:telco:<service>`, or `<TELCO_SOURCE>/<service>` when the deployment names its tenant (`TELCO_SOURCE=https://estate.example/tenants/swm/telco`). Compare the whole value |
| `partitionkey` | Events with the same key arrive in order. On telco's own types it is the aggregate, equal to `subject` |
| `dataschema` | The payload's schema; its path carries the major version |
| `dataclassification`, `dataregulation`, `datacategory` | `confidential`, `GDPR`, `standard` on every event: `data` names an account, contract or bill by id |
| `businessdate` | The day the fact belongs to; on a test clock not the day of `time` |
| `orderref` | The seller's order reference, on every event of a contract that came through `POST /signups` ([Selling](@/docs/selling.md)) |

A feed page's `next` is the cursor for the following page.

### Provenance

| Attribute | On an event a command caused | On an event an inbound event caused |
|---|---|---|
| `correlationid` | The request's `Correlation-Id` header (1 to 128 visible ASCII characters), otherwise a new UUIDv7 for the request | The inbound event's `correlationid`, or its `id` when it has none |
| `causationid` | The request's id, one per HTTP request | The inbound event's `id` |
| `authtype` | `api_key` | `service_account` |
| `authid` | The key's name from `TELCO_API_KEYS` (never a person's name) | The sender's configured name |

Send the same `Correlation-Id` on each command of one business process (a signup and its
activations) and their events share the chain; every response echoes it. An invalid
header starts a new chain. Events of a scheduled pass (endings, renewal notices,
closing months) carry none of the four. Correlate business objects on `orderref` or
`client_reference`, not on `correlationid`.

## Every type's data has a schema

Each event's payload is a Rust struct in the `telco-events` crate, with a generated JSON
Schema (draft 2020-12). Find it

- at the event's `dataschema` URL,
- in `GET /event-types` on contractd and billd, with the meaning and the source (a
  shared profile a service consumes under any type, such as contractd's
  [`appointment@1`](@/docs/appointments.md#connect-a-field-system), is listed there by
  `profile`, `dataschema` and `route`),
- as a downloadable schema, such as [bill held](../../schemas/events/v1/de.telco.bill.held.json),
- in the terminal: `telco events schema bill.held`,
- all at once as an [AsyncAPI 3.0](https://www.asyncapi.com/docs/reference/specification/v3.0.0)
  document at [`/schemas/asyncapi.json`](../../schemas/asyncapi.json)
  (`telco events asyncapi`): one message per type, the envelope and the signature headers.

Every schema is strict (`additionalProperties: false`). `data` carries ids, states, dates
and rule ids, **never** a name, an address, a contact or an amount: read those from the
API under your own rights.

**Compatibility.** A type is never renamed or removed; `data` only gains optional fields;
a fact that changes meaning gets a new type, emitted beside the old one.

## Role contracts

For facts the open-utility-stack describes in a shared profile, contractd also emits
an event with the profile's URN as `dataschema` and the profile document as `data`, in
the same transaction as telco's own event. Route on `dataschema`, not on the type.
`GET /event-types` lists them under `emits`.

`subject` and `partitionkey` follow the stack's envelope table and may be absent; a filter
on `subject` never matches an event without one.

| Type | `dataschema` | `subject` | `partitionkey` | Emitted when |
|---|---|---|---|---|
| `de.telco.customer.erased` | `urn:open-utility-stack:erasure:1` | the `client_reference` when set; never the person | none | a customer is erased ([Erase a customer](@/docs/erasure.md)) |
| `de.telco.erasure.confirmed` | `urn:open-utility-stack:erasure:1:confirmation` | the erasure answered (the incoming event's `id`) | none | telco answers another system's erasure |
| `de.telco.order.changed` | `urn:open-utility-stack:order:1` | the `client_reference` (the `order_reference`) | the order: the same `order_reference`, as telco keeps no other order id | a [signup](@/docs/selling.md) hand-over changes state |
| `de.telco.product.changed` | `urn:open-utility-stack:product-lifecycle:1` | the `product.id` (the contract id) | the `product.id` | a contract changes state |

**`order@1`** reports a `POST /signups` hand-over to the system that made it.
`client_reference` is the hand-over's `order_reference`, and the event carries it as
`orderref` too. Its items are the hand-over's subscriptions, numbered `1`, `2`, … in the
order they were sent, each naming the contract as its `product`;
`extensions["de.telco"].subscriptions` lists the subscription ids in the same order.

| `state` | When |
|---|---|
| `acknowledged` | the hand-over was taken; the contract awaits the § 54 Abs. 3 TKG approval |
| `inProgress` | the contract is effective and a subscription waits for activation (each activation reports again, with the item `completed`) |
| `completed` | every subscription is active; each item carries `effective`, its activation day |
| `partial`, `failed` | the last open subscription was activated or voided and some or all were voided: `reason.code` `market.rejected` when the network operator cancelled every one of them (S/PRI), else `other` |
| `cancelled` | the contract was voided without its approval: `reason.code` `other`, `extensions["de.telco"].rule` `DE-TKG-54-3-approval` |

A hand-over taken with its approval reports `acknowledged` and `inProgress` at once. A
replay of the hand-over reports nothing.

**`product-lifecycle@1`** reports a contract as the product (`product.id` the contract,
`product.account` its billing account, `contract` `telco:contract/{id}`, `sector`
`telco`), with `client_reference` when it came through a signup.

| `state` | When | `effective` |
|---|---|---|
| `created` | the contract was recorded | the day it was recorded |
| `active` | it became effective: concluded with the summary, or approved | its start, or the approval if later |
| `pendingTerminate` | a termination was received: `reason.code` `terminated-by-customer`, `extensions["de.telco"]` the `basis` and `rule` | its last day |
| `terminated` | the ending pass ended it | its last day |
| `cancelled` | it was voided without its approval | the day it was voided |

The profiles are vendored in [`schemas/profiles/`](../../schemas/profiles/order@1.schema.json);
check a document with the stack's `uv run contracts/check.py order@1 doc.json` (or
`product-lifecycle@1`, `erasure@1`).

## The types

| Type | Emitted by | Data |
|---|---|---|
| `de.telco.usage.batch-reconciled` | usaged | `id`, the completed voice batch. Poll `GET /usage/events` and fetch the redacted receipt by id. |
| `de.telco.customer.created` | contractd | `id` |
| `de.telco.customer.moved` | contractd | `id`, `from` — read the new address from contractd |
| `de.telco.billing-account.created` | contractd | `id`, `customer` |
| `de.telco.billing-account.changed` | contractd | `id`, `field` (`invoice_email`), `from` |
| `de.telco.contract.created` | contractd | `id`, `state` |
| `de.telco.contract.approved` | contractd | `id`, `state` — § 54 Abs. 3 TKG |
| `de.telco.contract.voided` | contractd | `id`, `state` |
| `de.telco.contract.termination-received` | contractd | `id`, `effective_on`, `basis`, `rule` |
| `de.telco.contract.renewal-notice-due` | contractd | `id`, `last_day_to_cancel`, `initial_term_end` — § 56 Abs. 3 TKG, once |
| `de.telco.contract.renewed` | contractd | `id`, `renewed_on`, `rule` |
| `de.telco.contract.term-extended` | contractd | `id`, `initial_months`, `rule` — § 66 Abs. 3 TKG |
| `de.telco.contract.ended` | contractd | `id`, `ended_on` |
| `de.telco.subscription.outage-credit-approved` | contractd | `id` (subscription), `case_id` — billd reads the frozen award |
| `de.telco.subscription.appointment-credit-approved` | contractd | `id` (subscription), `case_id` — billd reads the immutable award |
| `de.telco.subscription.created` | contractd | `id`, `contract`, `state` |
| `de.telco.subscription.activated` | contractd | `id`, `state` — billing starts |
| `de.telco.subscription.restricted` | contractd | `id`, `state` |
| `de.telco.subscription.restriction-lifted` | contractd | `id`, `state` |
| `de.telco.subscription.plan-changed` | contractd | `id`, `plan`, `book_version` |
| `de.telco.subscription.identifier-assigned` | contractd | `id`, `kind` — the value stays in contractd |
| `de.telco.subscription.termination-scheduled` | contractd | `id`, `state` |
| `de.telco.subscription.ended` | contractd | `id`, `state` |
| `de.telco.subscription.voided` | contractd | `id`, `state` |
| `de.telco.bill.sealed` | billd | `id`, `number` (`UE-…`, not an invoice number), `kind` (`invoice` or `final`), `billing_account` — the month is handed to the account system |
| `de.telco.bill.held` | billd | `billing_account`, `period`, `code`, `fix` (`field`, `operation`) |
| `de.telco.test.ping` | either | `webhook` — sent only by `POST /webhooks/{name}/test`, never on the feed |

## In Rust

Add the events crate and a JSON decoder to your Rust project:

```sh
cargo add telco-events --features envelope
cargo add standardwebhooks
```

```rust,ignore
use telco_events::envelope::{self, data_as};
use telco_events::{bill, contract};

// Standard Webhooks: HMAC-SHA256 over id.timestamp.body, ±5 minutes.
standardwebhooks::Webhook::new(&std::env::var("TELCO_WEBHOOK_SECRET")?)?.verify(&body, &headers)?;

// Refused without time, partitionkey or a known dataclassification.
let event = envelope::open(&body)?;
match event.ty() {
    bill::SEALED => {
        let sealed: bill::Sealed = data_as(&event)?; // refused if the data does not fit
        println!("{} sealed for {}", sealed.number, sealed.billing_account);
    }
    contract::TERMINATION_RECEIVED => {
        let t: contract::TerminationReceived = data_as(&event)?;
        println!("ends on {}", t.effective_on);
    }
    _ => {}
}
```

The envelope is [`cloudevents-kit`](https://docs.rs/cloudevents-kit)'s `Event`. With the
`schema` feature, `telco_events::schema(kind)` returns any type's schema.

## Receiving them

**Pull.** Read `GET /events` on contractd and billd or `GET /usage/events` on usaged. Store the returned `next` cursor per service and send it as `after` on the next request. To filter, add `filter=` with a URL-encoded [Subscriptions API filter](@/docs/webhooks.md#1-register) list, e.g. `[{"prefix":{"type":"de.telco.bill."}}]`. A page reads at most 1 000 stored events, so a filtered page may be empty while `next` moves on: keep asking until `next` stays. For the history of a few objects add `subjects=contract/…,bill/…` (1 to 50, separated by commas): the database selects them, however long the feed is.

**Push.** Register a webhook on contractd or billd ([Webhooks](@/docs/webhooks.md)), or
configure subscribers on the emitting service
(`TELCO_SUBSCRIBERS=crm=https://crm.example/telco`). Deliveries are signed, in order per
subscriber and retried with back-off; `410 Gone` pauses the subscriber
([Delivery](@/docs/services.md#delivery-and-the-inbox)).

## Watching them

`telco listen` follows the contract, billing and usage feeds, one line per event:

```text
$ just listen bill contract
● following contractd, billd and usaged ([{"any":[{"prefix":{"type":"de.telco.bill."}},{"prefix":{"type":"de.telco.contract."}}]}]) — Ctrl-C ends it
17:04:10 02.11.2027  contract.renewed                   contract/…3fe46a0c            renewed_on=2027-11-01 rule=DE-TKG-56-3-renewed
17:04:10 02.11.2027  bill.sealed                        bill/…e5fefc50                billing_account=…1bb2981b kind=invoice number=UE-2027-000021
17:04:10 02.11.2027  bill.held                          billing-account/…4670fc2a     code=bill.unknown-book fix=book_version period=2027-11
```

- `--type bill,contract.ended` filters (a bare aggregate means all its types),
  `--filter '<JSON list>'` takes any Subscriptions API filter; `--json` prints one
  envelope per line; `--all` starts from the beginning.
- `--webhook 127.0.0.1:9199 --secret whsec_…` receives deliveries instead: each signature
  is checked and a forged delivery is answered `401`.
- `telco events list` prints every type with its source and meaning.
