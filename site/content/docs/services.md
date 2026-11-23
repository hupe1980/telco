+++
title = "The services"
description = "contractd and billd: running them, their boundary, replacing one, the API, problems, events, delivery, the inbox, MCP and the passes."
weight = 95
+++

telco is a toolkit. The crates are what you build on; the services are what you run —
or replace. Each service owns its own schema, publishes its API, its events and its
tools, and is a thin shell over the published crates.

| Service | Port | Owns | You can replace it with |
|---|---|---|---|
| **contractd** | 9401 | Customers, billing accounts, contracts, subscriptions, identifiers; the renewal and ending passes; the renewal notice | Your CRM or order system |
| **billd** | 9402 | Price books, usage, the open bill, sealed bills and their documents, Stornorechnungen, ledger posting and balances | Another billing engine |

Commands and queries are REST. Facts cross as [CloudEvents](https://cloudevents.io) over
[Standard Webhooks](https://www.standardwebhooks.com): contractd delivers each event,
signed and in order, to billd's `/inbox`; billd reads what the resource is *now* from
contractd and bills from its own copy. A late fact is corrected by the next bill, never
by re-opening a sealed one.

To see them, open the [Desk](@/docs/desk.md): the operator's screens over both
services' APIs.

## Run them

```bash
just demo         # Docker only: the estate from one image, a year of bills, the Desk on :9400
just dev          # Postgres in Docker; contractd 9401, billd 9402 and the Desk 5179 here, one log
just seed         # a year of bills into just dev
just listen       # every event as it happens
just conformance contractd http://127.0.0.1:9401
```

**The image.** `ghcr.io/hupe1980/telco` holds `contractd`, `billd` and `telco`:
distroless, non-root, no shell, configured by environment only, base images pinned by
digest, released with SLSA provenance and an SBOM. Its health probe is the binary
itself (`contractd healthcheck`). `compose.yaml` is the demo built from it: Postgres,
both services, a seeder and the Desk's edge — the only service that publishes a port,
on 127.0.0.1:9400.

**Health.** `GET /health/live` answers 200 while the process serves (restart on this);
`GET /health/ready` answers 200 when the database answers and 503 with fixed reason
words otherwise (route on this); `GET /health` keeps the detail for people — clock,
database, subscribers behind. None needs a token, and none names a URL or an error.

Both services read:

| Variable | Meaning |
|---|---|
| `TELCO_LISTEN` | Default `127.0.0.1:9401` (contractd) or `127.0.0.1:9402` (billd) |
| `TELCO_DATABASE_URL` | The runtime role's connection: `contractd_app` or `billd_app`, DML on its own schema only |
| `TELCO_MIGRATION_URL` | The owner's connection (`contractd_owner`, `billd_owner`). When set, the schema is applied and the runtime role granted |
| `TELCO_RUNTIME_ROLE` | Default `contractd_app` / `billd_app` |
| `TELCO_API_KEYS` / `TELCO_API_KEYS_FILE` | Named keys, `;`- or line-separated: `name role secret [patterns]` — role `operator`, `integration` or `read`; secret ≥ 16 characters; patterns limit the events the key sees (`contract,customer.moved`). See [Keys and roles](#keys-and-roles) |
| `TELCO_WEBHOOK_KEY` | The master key webhook secrets are derived from (≥ 32 bytes); webhooks need it |
| `TELCO_CLOCK` | `system` (the Europe/Berlin date) or `test:YYYY-MM-DD` |
| `TELCO_ENVIRONMENT` | `production` (the default: refuses a test clock and plain-http links), `development` (no token means no auth) or `test` |
| `TELCO_PASS_INTERVAL_SECS` | Default 3600 |
| `TELCO_OPERATOR` | **Required.** A TOML file with the operator every document names ([example](https://github.com/hupe1980/telco/blob/main/deploy/operator.example.toml)); a field § 62 TKG or § 14 UStG requires that is missing stops the start |
| `TELCO_MCP` | `on` serves read-only MCP tools at `/mcp`; off by default |

contractd also reads:

| Variable | Meaning |
|---|---|
| `TELCO_RENEWAL_NOTICE_LEAD_DAYS` | Default 30 |
| `TELCO_SUBSCRIBERS` | Where events go: `billd=https://billd.example/inbox,crm=…` |
| `TELCO_SUBSCRIBER_<NAME>_SECRET` (or `…_SECRET_FILE`) | The signing secret per subscriber: `whsec_` + base64, or at least 32 bytes |
| `TELCO_SUBSCRIBER_<NAME>_TYPES` | Optional type patterns, e.g. `de.telco.contract.*` |

billd also reads:

| Variable | Meaning |
|---|---|
| `TELCO_SOURCE_URL` | Where contract facts are read: contractd, or what stands in its place |
| `TELCO_SOURCE_TOKEN` (or `…_FILE`) | billd's own token for those reads |
| `TELCO_INBOX_SECRETS` (or `…_FILE`) | The secrets a delivery may be signed with, comma-separated (rotation: list old and new) |
| `TELCO_PRICEBOOKS` | A directory of price-book directories; a plan assignment pins `id@version` |
| `TELCO_LEDGER_ID` | The ledger's id (default `telco.local/books`); the ledger lives in schema `ledger` |

Outside development, every URL must be `https` (loopback excepted). Each service checks
its configuration before starting and lists every problem at once, never a secret.

## Guarantees

- **Each service owns its data.** One schema and one role pair per service; a runtime
  role has no right on the other's schema, so a cross-service query is a permission
  error, not a convention.
- **One transaction per change.** Every state change commits with an append-only fact
  and its event, or none of them does — the event is the outbox.
- **History is append-only.** Facts, events, bills, their charges and files, and the
  inbox refuse UPDATE and DELETE, even to the owner.
- **Nothing lost, nothing applied twice.** A subscriber's cursor moves only after a 2xx;
  billd takes each event id once, in the transaction of its effect.
- **No full IBAN in billd.** contractd's reads serve it masked; billd stores and prints
  only `DE…3000`.
- **No overlaps.** The database refuses overlapping plan assignments and an identifier
  held twice, also when two requests race.
- **One clock.** Business dates come from the injected clock; a guard refuses
  `now()`/`current_date` in the services' SQL.

## Replace a service

The boundary is three published things per service: its OpenAPI document
(`GET /openapi.yaml`), its event catalogue (`GET /event-types`, each type with its
meaning and source) and its MCP tools. To stand where **contractd** stands, a CRM:

1. emits the contract facts — `de.telco.customer.*`, `de.telco.billing-account.*`,
   `de.telco.contract.*`, `de.telco.subscription.*` — as signed CloudEvents to billd's
   `/inbox`, subject `contract/{id}` and so on;
2. serves four reads billd calls with its own token: `GET /customers/{id}`,
   `/billing-accounts/{id}` (IBAN masked), `/contracts/{id}`, `/subscriptions/{id}`
   (with the plan assignments).

Then hold it to the boundary:

```bash
just conformance contractd https://crm.example --ids <customer>,<account>,<contract>,<subscription>
just conformance billd https://billd.example --secret "$TELCO_INBOX_SECRET"
```

Every check prints `✓` or `✗` with what was expected. The reference services pass the
same kit in `just test-db`. Prefer to skip a service altogether? Embed the crates
(`telco`, `telco-render`, `telco-events`) and call the domain directly.

## Delivery and the inbox

A delivery is `POST <subscriber>` with `content-type: application/cloudevents+json`
and the headers `webhook-id` (the event id), `webhook-timestamp` and
`webhook-signature` (`v1,` + base64 HMAC-SHA256 of `{id}.{timestamp}.{body}`).

| The receiver answers | contractd does |
|---|---|
| 2xx | Moves the cursor past the event |
| 410 | Pauses the subscriber (health shows it) |
| anything else, or no answer | Stops that subscriber and retries after 1 s, doubling to 5 min |

Events reach a subscriber in sequence order; a type filter skips but still moves on.
contractd's `GET /health` shows each subscriber's pending events, attempts and last
error.

billd's `POST /inbox` refuses a body over 64 KiB, then a signature that does not verify
or a timestamp more than five minutes off (`401 inbox.unauthenticated`) — before
reading or writing anything. A subject other than `customer|billing-account|contract|
subscription` + `/` + a UUID is taken as `ignored` and never requested. It answers
`{"outcome": "applied" | "ignored" | "gone" | "duplicate"}`, or `503
inbox.source-unavailable` when the source cannot be read now, so the sender tries again.

## The test clock

`PUT /clock` on contractd runs its passes and **delivers every resulting event before
it answers** (`delivered`, and `behind` naming any subscriber that could not take
them); set billd's clock after it, and billd seals on a current world. `just
demo-signup` does exactly that.

## API

All requests except the health routes, `/openapi.yaml`, `/event-types` and billd's
`/inbox` need `Authorization: Bearer <key>`. Bodies refuse unknown fields. Each
service's OpenAPI 3.1 document is `services/<service>/openapi.yaml`; a test keeps it
equal to the router's route table and to every problem code the service can return.

### Keys and roles

Each caller has its own named key, so the log, the webhooks and a revocation name *who*:

```sh
TELCO_API_KEYS="desk operator $DESK_KEY; crm integration $CRM_KEY contract,customer; bi read $BI_KEY"
```

| Role | May |
|---|---|
| `operator` | Everything: the Desk, every webhook, the test clock, credit notes |
| `integration` | Read, and the business operations an integration performs (sign-up, approval, termination, usage, its own webhooks) — not `PUT /clock`, not `POST /bills/{id}/credit-note` |
| `read` | `GET` only, and MCP's read-only tools |

A refusal is `403 auth.forbidden`, naming the key, its role and the route. The optional
patterns (`contract,customer.moved`; a bare aggregate means all its types) limit which
events the key sees — on `GET /events` and on every webhook it owns. Keys are compared in
constant time and never logged; rotate one by adding the new key under a new name, then
removing the old. A test holds the role table against every route of both services.

### Retrying safely

Any `POST` may carry `Idempotency-Key: <1–255 visible characters>`. A retry with the same
key gets the first answer again, with `Idempotent-Replayed: true` — never a second
customer, contract or credit note. Keys belong to the caller (two callers may use the same
string) and to the request: the same key with another method, path or body is `422
idempotency.mismatch`; a retry while the first is still running is `409
idempotency.in-progress`. A `5xx` answer is not kept, so it can be retried; everything
else is kept 24 hours.

### Webhooks

`POST /webhooks`, `GET /webhooks`, `GET|DELETE /webhooks/{name}`,
`POST /webhooks/{name}/test`, `GET /webhooks/{name}/deliveries`,
`POST /webhooks/{name}/replay` — an integration registers and runs its own subscriber; see
[Webhooks](@/docs/webhooks.md).

**contractd**

| Method and path | Does |
|---|---|
| `POST /signups` | A sold contract in one call — customer, account, contract, subscriptions — idempotent on the order reference, with a probe ([Selling](@/docs/selling.md)) |
| `POST /customers`, `GET /customers/{id}` | Customers |
| `GET /customers?q=` | Search by name or customer number (`KD-000001`): at least 2 characters, at most 20 customers with their accounts |
| `POST /customers/{id}/address` | The customer moves from `from` (today or earlier); bills sealed before keep the old address |
| `POST /billing-accounts`, `GET /billing-accounts/{id}` | Billing accounts: payment terms, VAT id, Leitweg-ID, Peppol id, invoice email, optional parent; `payment_method` `transfer` or `direct-debit` with `mandate_reference`, `mandate_signed_on` and `iban` (answers show it masked); customer number `KD-000001` |
| `GET /billing-accounts/{id}/contracts` | The account's contracts with their dates and subscriptions |
| `POST /billing-accounts/{id}/payment` | Transfer or direct debit from `from`, validated as at creation; answers show the IBAN masked |
| `POST /billing-accounts/{id}/invoice-email` | Where the invoices go (`null` removes it); a bill held for a missing one seals on the next pass |
| `POST /contracts`, `GET /contracts/{id}` | Contracts, with `initial_term_end`, `last_day_to_cancel`, `renewal_notice_due`, `renewed` |
| `POST /contracts/{id}/approval` | The § 54 Abs. 3 TKG approval in text form |
| `POST /contracts/{id}/void` | Voids an unapproved contract and its subscriptions |
| `POST /contracts/{id}/termination`, `GET …/termination-preview` | The effective date and the deciding rule |
| `GET /contracts/{id}/transparency?on=` | The TK-TransparenzV § 4 block |
| `GET /contracts/{id}/renewal-notice/html`, `…/pdf` | The § 56 Abs. 3 TKG renewal notice as of today |
| `POST /contracts/{id}/subscriptions` | A subscription with its first plan assignment; `term_months` and `term_extension_consent` for add-ons |
| `GET /subscriptions/{id}` | With plan assignments and identifiers over time |
| `POST /subscriptions/{id}/activation`, `…/restriction`, `…/restriction-lift` | Lifecycle steps |
| `POST /subscriptions/{id}/plan-change` | Ends the current assignment the day before `from` and starts the new one |
| `POST /subscriptions/{id}/identifiers` | Line id, MSISDN, IMSI or API key from a date |

**billd**

| Method and path | Does |
|---|---|
| `POST /inbox` | Signed contract facts (above) |
| `POST /usage` | At most 1 000 usage records per request; idempotent per subscription and id |
| `GET /billing-accounts/{id}/open-bill?period=` | The bill the next seal would produce (default: next month) |
| `GET /billing-accounts/{id}/open-bill/html?period=` | The same as the bill page, marked „Vorschau" — no number, no payment request, never stored |
| `GET /billing-accounts/{id}/holds` | The months that wait, each with `fix`: the one field to fix and the operation that fixes it |
| `GET /billing-accounts/{id}/bills`, `GET /bills/{id}` | Sealed bills and Stornorechnungen, with content and SHA-256 |
| `POST /bills/{id}/credit-note` | A full reversal with a reason: a „Stornorechnung" in the `ST-` series |
| `GET /bills/{id}/html` | The bill as an accessible page ([Documents](@/docs/documents.md)) |
| `GET /bills/{id}/pdf` | One PDF that is PDF/UA-1 and PDF/A-3b; business bills embed ZUGFeRD. Typeset once, stored, `ETag` = SHA-256 |
| `GET /bills/{id}/xml` | The business bill's e-invoice: XRechnung (UBL) with a Leitweg-ID, ZUGFeRD (CII) otherwise |
| `GET /billing-accounts/{id}/balance` | The receivable, from the ledger |
| `GET /holds` | Every month that waits, across accounts, with name, customer number and `fix` — the Desk's Eingang |
| `GET /price-books` | The loaded books |
| `GET /price-books/{ref}` | A book (`example-fibre@2026-11`): plans with their regular-month gross, golden tests with their result |
| `GET /price-books/diff?old=&new=` | What `new` does to the bills against `old` — the same function as `telco price diff` |
| `GET /quote?plan=book@version/plan&start=` | The first bill, the next and each later price step, with one sentence to show — the composition a seal runs ([Selling](@/docs/selling.md)) |

**Both:** `GET /health/live`, `GET /health/ready`, `GET /events?after=&limit=&types=&subjects=` (the feed; `subjects` is a
comma-separated list of at most 50, such as `bill/…,contract/…`), `GET /event-types`,
`GET /openapi.yaml`, `GET /health`, and with a test clock `GET /clock`, `PUT /clock`.

## MCP

With `TELCO_MCP=on`, each service serves stateless MCP (streamable HTTP) at `/mcp` on
its own port, behind the same token. Every tool reads and calls the same function as
its REST twin; a change is a REST operation a person performs, and the server's
instructions say which. A replaced service takes its tools with it, so there is no
gateway.

| Service | Tools |
|---|---|
| contractd | `get_customer`, `get_contract`, `get_contract_dates` (the § 4 block and when a termination arriving on a day would take effect, with the rule), `get_subscription` |
| billd | `get_bill`, `explain_bill` (every line with its „Warum?" — quote it, never recompute it), `list_bills`, `get_open_bill`, `list_price_books`, `quote_plan` (what a plan will cost from a day) |

## Problems

Errors are `application/problem+json` (RFC 9457) with `code`, `detail`, and `rule` and
`fix` where they apply, and `pointer` — a JSON pointer into the request
(`/account/iban`) — where the problem is about one part of it. Each problem's `type`
links to its row here. They never echo personal data from the request.

| Code | Status | Meaning |
|---|---|---|
| <a id="auth.missing"></a>`auth.missing` | 401 | No token, or a wrong one |
| <a id="auth.forbidden"></a>`auth.forbidden` | 403 | The key's role may not do this ([Keys and roles](#keys-and-roles)) |
| <a id="request.invalid"></a>`request.invalid` | 422 | Unknown field, wrong type, missing reference, or a value out of range |
| <a id="request.too-large"></a>`request.too-large` | 413 | Body over 64 KiB |
| <a id="not-found"></a>`not-found` | 404 | No such resource |
| <a id="internal"></a>`internal` | 500 | Something failed that the request did not cause; the log has the detail |
| <a id="idempotency.invalid"></a>`idempotency.invalid` | 422 | An `Idempotency-Key` that is not 1–255 visible ASCII characters |
| <a id="idempotency.mismatch"></a>`idempotency.mismatch` | 422 | The key was used for another request; use a new key |
| <a id="idempotency.in-progress"></a>`idempotency.in-progress` | 409 | The first request with this key is still running; retry in a moment |
| <a id="webhook.url-forbidden"></a>`webhook.url-forbidden` | 422 | Not `https`, credentials in the URL, or a host that is not public |
| <a id="webhook.exists"></a>`webhook.exists` | 409 | A webhook or configured subscriber has this name |
| <a id="webhook.configured"></a>`webhook.configured` | 409 | A configured subscriber is changed in the configuration, not the API |
| <a id="webhook.limit"></a>`webhook.limit` | 409 | A key owns at most 20 webhooks |
| <a id="webhook.unconfigured"></a>`webhook.unconfigured` | 503 | The service has no `TELCO_WEBHOOK_KEY` |
| <a id="webhook.orphaned"></a>`webhook.orphaned` | 409 | The key that owns the webhook is no longer configured |
| <a id="signup.conflict"></a>`signup.conflict` | 409 | The order reference was already signed up with another request; the same request again answers the first answer |
| <a id="contract.term-too-long"></a>`contract.term-too-long` | 422 | § 56 Abs. 1 TKG |
| <a id="contract.notice-too-long"></a>`contract.notice-too-long` | 422 | § 309 Nr. 9 lit. c BGB |
| <a id="contract.invalid-terms"></a>`contract.invalid-terms` | 422 | Out of range |
| <a id="contract.awaiting-approval"></a>`contract.awaiting-approval` | 409 | § 54 Abs. 3 TKG: activation before approval |
| <a id="contract.state"></a>`contract.state` | 409 | The contract's state does not allow this |
| <a id="contract.not-effective"></a>`contract.not-effective` | 409 | Not an effective contract |
| <a id="contract.already-terminated"></a>`contract.already-terminated` | 409 | A termination is already recorded |
| <a id="contract.no-transparency-block"></a>`contract.no-transparency-block` | 404 | A business contract, or a term of one month or less |
| <a id="contract.addon-extends-term"></a>`contract.addon-extends-term` | 409 | § 66 Abs. 3 TKG |
| <a id="subscription.transition"></a>`subscription.transition` | 409 | A lifecycle step that is not allowed |
| <a id="subscription.plan-overlap"></a>`subscription.plan-overlap` | 409 | The database refused an overlapping assignment |
| <a id="identifier.taken"></a>`identifier.taken` | 409 | Another subscription holds this identifier in that period |
| <a id="account.parent-mismatch"></a>`account.parent-mismatch` | 422 | The parent account must belong to the same customer |
| <a id="account.customer-mismatch"></a>`account.customer-mismatch` | 422 | The billing account must belong to the customer |
| <a id="account.invalid-iban"></a>`account.invalid-iban` | 422 | The IBAN fails its check digits or national format |
| <a id="account.mandate-incomplete"></a>`account.mandate-incomplete` | 422 | A direct debit without mandate reference, signature date or IBAN |
| <a id="account.no-creditor-id"></a>`account.no-creditor-id` | 409 | The operator has no creditor id, so it cannot collect by direct debit |
| <a id="letter.not-applicable"></a>`letter.not-applicable` | 409 | No renewal notice: business, non-renewing or terminated contract, or past the last day to cancel |
| <a id="usage.conflict"></a>`usage.conflict` | 409 | A known usage id arrived with other content |
| <a id="usage.period-closed"></a>`usage.period-closed` | 409 | The record's month is already billed |
| <a id="usage.unknown-subscription"></a>`usage.unknown-subscription` | 422 | No such subscription |
| <a id="input.invalid"></a>`input.invalid` | 422 | A value the core cannot read: a plan reference that is not `book@version/plan`, a date that is not `YYYY-MM-DD` |
| <a id="rate.unknown-plan"></a>`rate.unknown-plan` | 422 | The book has no such plan |
| <a id="bill.unknown-book"></a>`bill.unknown-book` | 422 | The open bill needs a price-book version that is not loaded |
| <a id="bill.mixed-prices"></a>`bill.mixed-prices` | 422 | Gross and net books on one account |
| <a id="bill.already-credited"></a>`bill.already-credited` | 409 | The bill already has a credit note |
| <a id="bill.not-creditable"></a>`bill.not-creditable` | 409 | A credit note cannot be credited |
| <a id="bill.no-einvoice"></a>`bill.no-einvoice` | 409 | A consumer bill has no e-invoice |
| <a id="bill.einvoice-invalid"></a>`bill.einvoice-invalid` | 422 | A credit note's e-invoice would not validate (a seal is held instead) |
| <a id="document.issuer-invalid"></a><a id="document.payment-invalid"></a>`document.issuer-invalid`, `document.payment-invalid` | 422 | The document could not be built |
| <a id="render.busy"></a>`render.busy` | 503 | Every typesetting slot is busy; retry |
| <a id="render.failed"></a>`render.failed` | 500 | Typesetting failed |
| <a id="ledger.unavailable"></a>`ledger.unavailable` | 503 | The ledger cannot be read |
| <a id="inbox.unauthenticated"></a>`inbox.unauthenticated` | 401 | A delivery whose signature, headers or timestamp do not verify |
| <a id="inbox.source-unavailable"></a>`inbox.source-unavailable` | 503 | billd cannot read the source now; deliver again later |

## Events

Each service serves its own feed, `GET /events`, as `{ events, next }`, oldest first;
every event is a [CloudEvents 1.0](https://github.com/cloudevents/spec) envelope — byte
for byte what a delivery carries:

```json
{
  "specversion": "1.0",
  "id": "01a1e9c2-2e01-7423-a0a3-722983ab028c",
  "source": "urn:telco:billd",
  "type": "de.telco.bill.sealed",
  "subject": "bill/01a1e9c2-2e01-7423-a0a3-722983ab028c",
  "time": "2026-10-05T06:00:01Z",
  "datacontenttype": "application/json",
  "dataschema": "https://hupe1980.github.io/telco/schemas/events/de.telco.bill.sealed.json",
  "sequence": "42",
  "businessdate": "2026-10-05",
  "data": { "id": "…", "number": "RE-2026-000001", "kind": "invoice", "billing_account": "…" }
}
```

- **Read on:** pass `next` as `after`. `?types=de.telco.bill.*,de.telco.contract.ended`
  returns only matching types (`*` is any run of characters).
- **De-duplicate** on `id`; **order** by `sequence` within one `source`. Delivery is at
  least once.
- **`time`** is when telco recorded the fact; **`businessdate`** the day it belongs to
  (on a test clock the two differ).
- **`data`** carries ids, states, dates and rule ids only — never a name, an address,
  an amount or an identifier value. Fetch the resource for more.
- **A type is a promise.** It is never renamed or removed, and `data` only gains
  optional fields; a fact that changes meaning gets a new type.
- **`data` has a schema.** Every type's data is a payload type in
  [`telco-events`](https://crates.io/crates/telco-events), and its JSON Schema is
  published — at the event's `dataschema`, in `GET /event-types` and in
  [`schemas/events/`](https://github.com/hupe1980/telco/tree/main/schemas/events). See
  [Events](@/docs/events.md) for reading them typed and verifying deliveries.

| Source | Event types |
|---|---|
| `urn:telco:contractd` | `de.telco.customer.created`, `.moved`; `de.telco.billing-account.created`, `.changed` |
| | `de.telco.contract.created`, `.approved`, `.voided`, `.termination-received`, `.renewal-notice-due`, `.renewed`, `.term-extended`, `.ended` |
| | `de.telco.subscription.created`, `.activated`, `.restricted`, `.restriction-lifted`, `.plan-changed`, `.identifier-assigned`, `.termination-scheduled`, `.ended`, `.voided` |
| `urn:telco:billd` | `de.telco.bill.sealed`, `.held` (with the code and failed e-invoice rules), `.credited` (ids, number and kind only) |

## Passes

Every hour, and whenever the test clock is set:

- **contractd — renewals**: emits the renewal notice once on its due date (§ 56 Abs. 3
  TKG), and records the renewal once after the initial term ends without a termination.
- **contractd — endings**: ends contracts whose termination took effect, and
  non-renewing contracts after their term, together with their subscriptions.
- **billd — seal**: seals every due month of every billing account, in order
  ([Bills](@/docs/billing.md)).
- **billd — posting**: books staged documents into the ledger, idempotently.

Each pass runs behind an advisory lock, so a second instance skips. Each change carries
a dedup key, so re-running inserts nothing. Due dates are compared as "on or before
today", so a missed day is caught up.
