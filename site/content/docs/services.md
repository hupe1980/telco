+++
title = "Run the operator services"
description = "Start the services, configure credentials, and look up their APIs, passes and error codes."
weight = 95

[extra]
topic = "Operate the services"
+++

Each domain service owns a PostgreSQL schema and an HTTP API. Commands and queries are REST; facts cross as signed [CloudEvents](@/docs/events.md).

| Service | Port | Owns | Replace it with |
|---|---|---|---|
| **contractd** | 9401 | Customers, billing accounts, contracts, subscriptions, identifiers; renewal and ending passes | Your CRM or order system |
| **billd** | 9402 | Price books, usage, open and sealed bills, their documents, Stornorechnungen, staged bookings | Another billing engine |
| **usaged** | 9403 | Outbound voice classification, switch receipts, itemisation and its retention | Your mediation platform |
| **accountingd** | 9404 | Invoice balances, bank receipts, journal, prepaid wallets | Your ERP |
| **chargingd** | 9405 | Network quota, settlement and session evidence | Your charging function |
| **portald** | 9406 | Customer API, overview and mailbox; stateless | A compatible customer gateway |
| **agentd** (optional) | 9408 | Reply drafts and their run journal | Wording a checked bill explanation for a customer reply |

contractd delivers each event, signed and in order, to billd's `/inbox`; billd reads the resource's current state from contractd and bills from its own copy. A late fact is corrected by the next bill, never by re-opening a sealed one.

## Run them

```bash
just demo         # Docker Compose: the estate, a year of bills, the Desk on :9400
just dev          # local services and the Desk on :5179, PostgreSQL in Docker
just seed         # a year of bills into just dev
just listen       # every event as it happens
just conformance contractd http://127.0.0.1:9401
```

Compose binds the [Desk](@/docs/desk.md) to loopback port 9400 and the customer API to 9406.

### Probes and metrics

Each daemon serves these on its operations listener (`TELCO_OPS_LISTEN`, default the public port + 100, so 9501–9506), never on the public port:

| Path | Answer |
|---|---|
| `GET /livez` | 200 while the process serves. Restart on this one only |
| `GET /readyz` | 200 when the database answers, otherwise 503 `database: unavailable`. Route on this one |
| `GET /metrics` | OpenMetrics text (`application/openmetrics-text; version=1.0.0`) |

Metrics: `telco_http_server_requests_total{service,route,method,status}`, `telco_http_server_request_duration_seconds{service,route,method}` (histogram; `route` is the template such as `/contracts/{id}`, or `unmatched`), and, read at scrape time, `telco_outbox_pending_events{service,subscriber}` and `telco_delivery_failures{service,subscriber}` (consecutive failures). No label carries a path, id, account or address. `<service> healthcheck` asks `/readyz` (for container probes). contractd's authenticated `GET /status` shows the business date, the clock and each subscriber's backlog.

### Configuration

| Variable | Meaning |
|---|---|
| `TELCO_LISTEN` | Default `127.0.0.1:` + the service's port. agentd reads `AGENTD_LISTEN` (default `127.0.0.1:9408`) |
| `TELCO_OPS_LISTEN` | The operations listener. Default: the host of `TELCO_LISTEN`, port + 100. Must differ from `TELCO_LISTEN` |
| `TELCO_SOURCE` | Absolute URI without trailing slash naming the tenant; events carry `<TELCO_SOURCE>/<service>` as `source` (unset: `urn:telco:<service>`). Same value on every service |
| `TELCO_DATABASE_URL` | The runtime role (`<service>_app`): DML on its own schema only |
| `TELCO_MIGRATION_URL` | The owner role (`<service>_owner`). When set, the schema is applied and the runtime role granted |
| `TELCO_RUNTIME_ROLE` | Default: the service name + `_app` |
| `TELCO_API_KEYS` / `TELCO_API_KEYS_FILE` | Named keys, `;`- or line-separated: `name role secret [scope]`; secrets of at least 16 characters. See [Keys and roles](#keys-and-roles) |
| `TELCO_WEBHOOK_KEY` | Master key for webhook secrets (≥ 32 bytes); webhooks need it |
| `TELCO_CLOCK` | `system` (the Europe/Berlin date) or `test:YYYY-MM-DD` |
| `TELCO_ENVIRONMENT` | `production` (default; refuses a test clock and plain-http links), `development` or `test` |
| `TELCO_PASS_INTERVAL_SECS` | Default 3600 |
| `TELCO_OPERATOR` | **Required.** TOML file with the operator every document names ([example](../../examples/operator.example.toml)); a field § 62 TKG or § 14 UStG requires that is missing stops the start |
| `TELCO_PUBLIC_PLANS` | Pinned tariffs for billd's anonymous `/mcp/public`, comma-separated. Default empty |
| `TELCO_MCP` | `on` enables the [MCP tools](#mcp). Default off |
| `RUST_LOG` | What is logged, as a `tracing` filter. Default `info,sqlx::postgres::notice=warn` |
| `LOG_FORMAT` | `text` (default) or `json`, one object per line; the image sets `json` |

contractd:

| Variable | Meaning |
|---|---|
| `TELCO_RENEWAL_NOTICE_LEAD_DAYS` | Default 30 |
| `TELCO_SUBSCRIBERS` | Where events go: `billd=https://billd.example/inbox,crm=…` |
| `TELCO_SUBSCRIBER_<NAME>_SECRET` (or `…_SECRET_FILE`) | Signing secret per subscriber: `whsec_` + base64, or at least 32 bytes |
| `TELCO_SUBSCRIBER_<NAME>_FILTERS` | Optional [Subscriptions API filters](@/docs/webhooks.md#1-register) as JSON, e.g. `[{"prefix":{"type":"de.telco.contract."}}]` |
| `TELCO_CONTRACTD_INBOX_<SENDER>` (or `…_FILE`) | A sender's `whsec_…` secrets for `POST /inbox`, comma-separated. [Another system's erasure](@/docs/erasure.md#another-system-s-erasure) |

billd:

| Variable | Meaning |
|---|---|
| `TELCO_SOURCE_URL` | Where contract facts are read: contractd, or what stands in its place |
| `TELCO_SOURCE_TOKEN` (or `…_FILE`) | billd's token for those reads |
| `TELCO_INBOX_SECRETS` (or `…_FILE`) | Secrets a delivery may be signed with, comma-separated (rotation: list old and new) |
| `TELCO_PRICEBOOKS` | A directory of price-book directories; a plan assignment pins `id@version` |
| `TELCO_ACCOUNTING_URL` | accountingd or ERP base URL |
| `TELCO_BOOKING_TOKEN` (or `…_FILE`) | Booking credential for that service |

accountingd reads `TELCO_LEDGER_ID` (default `telco.local/books`; the ledger lives in schema `ledger`); see [Reconcile bank payments](@/docs/payments.md). usaged: [Voice imports](@/docs/voice-imports.md) · [Itemisation](@/docs/voice-itemisation.md). chargingd: [Online charging](@/docs/online-charging.md). portald: [Customer portal API](@/docs/portal-api.md) · [Host the customer portal](@/docs/selfcare.md).

Outside development every URL must be `https` (loopback excepted). Each service checks its configuration before starting and lists every problem at once, never a secret.

## Guarantees

- **Each service owns its data.** One schema and role pair per service; a cross-service query is a permission error.
- **One transaction per change.** A state change commits with its append-only fact and its event (the outbox), or not at all.
- **Append-only history.** Facts, events, bills, their charges and files, and the inbox refuse UPDATE and DELETE, even to the owner.
- **Nothing lost, nothing applied twice.** A subscriber's cursor moves only after a 2xx; billd takes each event id once, in the transaction of its effect.
- **No full IBAN in billd.** contractd serves it masked; billd stores and prints only `DE…3000`.
- **No overlaps.** The database refuses overlapping plan assignments and an identifier held twice, also under races.
- **One clock.** Business dates come from the injected clock; a guard refuses `now()`/`current_date` in service SQL.

## Replace a service

To stand where contractd stands, a CRM:

1. sends `de.telco.customer.*`, `billing-account.*`, `contract.*` and `subscription.*` as signed CloudEvents to billd's `/inbox`, subject `contract/{id}` and so on;
2. serves the four reads billd calls with its own token: `GET /customers/{id}`, `/billing-accounts/{id}` (IBAN masked), `/contracts/{id}`, `/subscriptions/{id}` (with plan assignments).

Check it against the boundary:

```bash
just conformance contractd https://crm.example --ids <customer>,<account>,<contract>,<subscription>
just conformance billd https://billd.example --secret "$TELCO_INBOX_SECRET"
```

Each check prints `✓` or `✗` with what was expected; the reference services pass the same kit in `just test-db`. To skip the services altogether, embed `telco-core`, `telco-render` and `telco-events`.

## Delivery and the inbox

A delivery is `POST <subscriber>` with `content-type: application/cloudevents+json` and the Standard Webhooks headers `webhook-id` (the event id), `webhook-timestamp` and `webhook-signature` (`v1,` + base64 HMAC-SHA256 of `{id}.{timestamp}.{body}`). Events go out in feed order; a type filter skips but still advances.

| The receiver answers | contractd |
|---|---|
| 2xx | Moves the cursor past the event |
| 410 | Pauses the subscriber (`GET /status` shows it) |
| anything else, or nothing | Retries that subscriber after 1 s, doubling to 5 min |

billd's `POST /inbox` refuses, before reading or writing anything, a body over 64 KiB and a signature or timestamp (more than five minutes off) that does not verify (`401 inbox.unauthenticated`). A subject other than `customer|billing-account|contract|subscription/<uuid>` is `ignored`. It answers `{"outcome": "applied" | "ignored" | "gone" | "duplicate"}`, or `503 inbox.source-unavailable` so the sender retries.

contractd's `POST /inbox` takes other systems' events; the sender is whoever's secret verifies. Both inboxes take an event once per (sender, `source`, `id`); the same `source` and `id` from another sender is `409 inbox.conflict`, a missing or unknown `dataclassification` `422 inbox.classification`. contractd acts on `erasure@1` ([Erase a customer](@/docs/erasure.md#another-system-s-erasure)) and ignores anything else.

## Passes

Every `TELCO_PASS_INTERVAL_SECS`, and whenever the test clock is set:

- **contractd — renewals**: the renewal notice once on its due date (§ 56 Abs. 3 TKG); the renewal once the initial term ends without a termination.
- **contractd — endings**: ends contracts whose termination took effect, and non-renewing contracts after their term, with their subscriptions.
- **billd — seal**: seals every due month of every billing account, in order ([Bills](@/docs/billing.md)).
- **billd — posting**: sends staged documents to accountingd, idempotently.

Each pass runs behind an advisory lock (a second instance skips) and with dedup keys, so a re-run inserts nothing; due dates are "on or before today", so a missed day is caught up.

### The test clock

Set the clocks with `PUT /clock` in this order: contractd (it delivers the day's events and lists subscribers still behind), accountingd (prepaid month boundaries), chargingd (expires grants), billd (seals), usaged (retention). The Desk's **Zeitreise**, `telco demo` and `just demo-signup` do this for all five.

## API

Private routes take `Authorization: Bearer <key>`. Bodies refuse unknown fields. Each service serves its OpenAPI 3.1 document at `GET /openapi.yaml` (source `services/<service>/openapi.yaml`, held equal to the routes and problem codes by tests); portald's is `/api/v1/portal/openapi.yaml`. Poll events with `GET /events` on contractd and billd and `GET /usage/events` on usaged ([Events](@/docs/events.md)); register your own subscriber with `/webhooks` ([Webhooks](@/docs/webhooks.md)).

### Keys and roles

Each caller has its own named key, so logs, webhooks and revocations name *who*:

```sh
TELCO_API_KEYS="desk operator $DESK_KEY; crm integration $CRM_KEY contract,customer; bi read $BI_KEY"
```

| Role | May |
|---|---|
| `operator` | The Desk, carrier order oversight, every webhook, the test clock, credit notes, rating case exports |
| `integration` | Read, and the business operations an integration performs (signup, approval, termination, usage, its own webhooks); not `PUT /clock`, not credit notes |
| `read` | Read APIs and the read-only MCP tools |
| `field` | Submit field evidence on assigned appointment cases |
| `booking` | Accounting bookings, statutory credits, prepaid enrollments and charge revisions; read receivables and credit basis; execute approved goodwill and tariff changes |
| `fault-desk` | Timestamped outage and repair observations, bound to the original sender |
| `drafter` | Read bill explanations from billd, for agentd |
| `billing-source` | billd reading contract resources and approved awards from contractd |
| `outage-receipt` | contractd reading posted outage receipts from accountingd |
| `finance` | DATEV batches on accountingd; the pending booking count on billd. [Finance export](@/docs/finance-export.md) |
| `mediation` | Deliver classified fixed-line batches to billd; read invoice facts for itemisation and deletion |
| `switch` | Import mobile batches at billd or voice CSV/JSON at usaged as the named source; read its receipts. [Mobile usage](@/docs/mobile-usage.md) · [Voice imports](@/docs/voice-imports.md) |
| `charging` | chargingd calling the entitlement and wallet owners. [Online charging](@/docs/online-charging.md) |
| `charging-client` | A named network function or API consumer requesting grants at chargingd |
| `bill-reader:<account-uuid>` | TMF678 bills of one account. [Partner bills](@/docs/tmf-bills.md) |
| `usage-reader:<account-uuid>` | TMF635 traffic records of one account. [Mobile usage](@/docs/mobile-usage.md) |
| `reviewer` | Inspect the proposal queue and decide under a personal identity |
| `proposer:<account-uuid>` | Capture evidence, draft answers and propose remedies for one account |
| `reply-delivery` | Poll approved customer replies and acknowledge delivery |
| `prepaid-oss` | Poll prepaid network proposals and acknowledge a revision. [Prepaid](@/docs/prepaid.md) |
| `customer:<account-uuid>` | One account's portal, invoices, itemisation, prepaid wallet and meters; held by the customer portal |
| `carrier` | Its own orders and S/PRI messages. [Open-access provisioning](@/docs/open-access.md) |

A missing or wrong token is `401 auth.missing` with a Bearer challenge; a role that may not call the route is `403 auth.forbidden`, naming the key, its role and the route. An optional scope limits the events a key reads on `GET /events` and on its webhooks: comma-separated full types (`de.telco.customer.moved`) or prefixes ending in `.` (`de.telco.contract.`); none grants all. Keys are compared in constant time and never logged.

### Rotate an API credential

Keep the caller's name; both secrets authenticate as the same caller meanwhile.

```sh
export TELCO_API_KEYS="${TELCO_API_KEYS:?existing entries required}; crm integration ${CRM_NEW:?replacement required} contract,customer"
```

1. Add the new entry beside the old one and roll it out to every replica that accepts this caller.
2. Switch the client to the new secret. Its webhooks still belong to `crm`, and an idempotent retry still returns its original answer.
3. Remove the old entry and roll out again; the old secret then gets `401 auth.missing`.

Inline and `TELCO_API_KEYS_FILE` entries are validated together: every secret is unique, and entries sharing a name must have the same role and scope.

### Retrying safely

On contractd and billd a `POST` may carry `Idempotency-Key` (1–255 visible ASCII characters). A retry with the same key gets the first answer again with `Idempotent-Replayed: true`. Keys are per caller; the same key on another method, path or body is `422 idempotency.mismatch`, and a retry while the first runs is `409 idempotency.in-progress`. A `5xx` is not kept; any other answer is kept 24 hours.

## MCP

With `TELCO_MCP=on`, contractd and billd serve read tools at `/mcp`, each calling the same function as its REST route. billd also serves `propose_credit`, `propose_plan_switch` and `propose_dispute_answer` at `/agent/mcp`; they create Desk items for [human review](@/docs/agent-assistance.md). The anonymous `/mcp/public` offers only quotes and receipt checks over `TELCO_PUBLIC_PLANS` ([Publish a tariff](@/docs/public-checks.md)).

| Service | Tools |
|---|---|
| contractd | `get_customer`, `get_contract`, `get_contract_dates` (the § 4 block and when a termination arriving on a day takes effect), `get_subscription` |
| billd | `get_bill`, `explain_bill` (each line with its „Warum?"; quote it, never recompute it), `list_bills`, `get_open_bill`, `list_price_books`, `quote_plan` |

## Problems

Errors are `application/problem+json` (RFC 9457) with `code`, `detail`, and where they apply `rule`, `fix` and `pointer` (a JSON pointer into the request, such as `/account/iban`). Each problem's `type` links to its row here. No problem echoes personal data from the request.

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
| <a id="webhook.orphaned"></a>`webhook.orphaned` | 409 | The key that owns the webhook is not configured |
| <a id="webhook.filters"></a>`webhook.filters` | 422 | A filter is not valid CloudEvents Subscriptions JSON; the pointer names it |
| <a id="signup.conflict"></a>`signup.conflict` | 409 | The order reference was signed up with another request; the same request again gets the first answer |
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
| <a id="voice.delivery-pending"></a>`voice.delivery-pending` | 503 | billd is unavailable; retry the same batch and bytes |
| <a id="evn.preference"></a>`evn.preference` | 422 | Record the subscriber’s choice and required declaration evidence. |
| <a id="evn.timestamp"></a>`evn.timestamp` | 422 | Supply an offset-aware answer time. |
| <a id="evn.billing-unavailable"></a>`evn.billing-unavailable` | 503 | billd's sealed invoice facts are unreachable; retry |
| <a id="evn.protection-unavailable"></a>`evn.protection-unavailable` | 503 | Load the confidential current-quarter list in usaged, then retry |
| <a id="evn.render"></a>`evn.render` | 500 | The itemisation PDF failed; retry, then check the logs |
| <a id="bill.replay-expired"></a>`bill.replay-expired` | 410 | The fixed-line call evidence has expired; use the sealed invoice and its line explanations |
| <a id="bill.dispatch-conflict"></a>`bill.dispatch-conflict` | 409 | A different dispatch receipt already exists |
| <a id="voice.batch-conflict"></a>`voice.batch-conflict` | 409 | Retry with the original batch UUID, credential and bytes; a corrected export takes a new UUID |
| <a id="online.source-unavailable"></a>`online.source-unavailable` | 503 | The contract service is unreachable; retry the grant |
| <a id="online.entitlement"></a>`online.entitlement` | 409 | Check the active prepaid subscription, service date and prior offline activity in the month. |
| <a id="online.conflict"></a>`online.conflict` | 409 | An online report or observation already uses this identifier with other facts |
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
| <a id="quote.busy"></a>`quote.busy` | 503 | Both anonymous calculation slots are busy; retry |
| <a id="render.busy"></a>`render.busy` | 503 | Every typesetting slot is busy; retry |
| <a id="render.failed"></a>`render.failed` | 500 | Typesetting failed |
| <a id="agent.evidence-stale"></a>`agent.evidence-stale` | 409 | The wallet snapshot changed; capture fresh evidence before approval or dispatch |
| <a id="datev.selection"></a>`datev.selection` | 422 | Supply the booking month, journal, adviser and client. Use a page size between 1 and 100. |
| <a id="datev.cursor"></a>`datev.cursor` | 422 | Continue with the cursor and fiscal scope from the preceding page, or restart the list. |
| <a id="datev.month"></a>`datev.month` | 422 | Select the current or a past month in YYYY-MM format. |
| <a id="datev.unconfigured"></a>`datev.unconfigured` | 503 | Install an approved fiscal profile and configure the billing-close peer. |
| <a id="datev.peer-unavailable"></a>`datev.peer-unavailable` | 503 | Check billing readiness, its origin and the finance read credential. |
| <a id="datev.reconciliation"></a>`datev.reconciliation` | 409 | Check the currency, precision and source entries against the EUR journal. |
| <a id="datev.stale"></a>`datev.stale` | 409 | Journal or profile changed. Review a fresh preview. |
| <a id="datev.not-found"></a>`datev.not-found` | 404 | Check the issued batch UUID and one-based file number. |
| <a id="datev.pending"></a>`datev.pending` | 409 | Resolve pending bookings or finish opening-balance reconciliation. |
| <a id="datev.limit"></a>`datev.limit` | 422 | The journal exceeds the supported position limit |
| <a id="datev.busy"></a>`datev.busy` | 409 | A close operation is running. Retry the preview. |
| <a id="datev.digest"></a>`datev.digest` | 422 | Use the SHA-256 digest returned by the preview. |
| <a id="datev.conflict"></a>`datev.conflict` | 409 | Retrieve the receipt for this UUID or issue a new reviewed command. |
| <a id="datev.empty"></a>`datev.empty` | 409 | All eligible entries are already issued or the month has no postings. |
| <a id="datev.tax"></a>`datev.tax` | 422 | Obtain adviser approval for the gross prepaid tax treatment. |
| <a id="datev.mapping"></a>`datev.mapping` | 422 | Check the journal entry against the client’s approved account mappings. |
| <a id="datev.control"></a>`datev.control` | 409 | Reconcile the mapped rows against both sides of the original posting. |
| <a id="datev.format"></a>`datev.format` | 422 | A posted entry or date cannot be represented by the selected DATEV format. |
| <a id="ledger.unavailable"></a>`ledger.unavailable` | 503 | The ledger cannot be read |
| <a id="inbox.unauthenticated"></a>`inbox.unauthenticated` | 401 | A delivery whose signature, headers or timestamp do not verify |
| <a id="inbox.source-unavailable"></a>`inbox.source-unavailable` | 503 | billd cannot read the source; deliver again later |
| <a id="inbox.conflict"></a>`inbox.conflict` | 409 | Another sender already delivered an event with this `source` and `id` |
| <a id="inbox.classification"></a>`inbox.classification` | 422 | The event has no `dataclassification`, or one the reader does not know |
| <a id="erasure.contract-active"></a>`erasure.contract-active` | 409 | The customer still has a contract awaiting approval or in effect; erase after it ends ([erasure](@/docs/erasure.md)) |

### Carrier provisioning

| Code | HTTP | Meaning |
|---|---|---|
| <a id="carrier.binding"></a>`carrier.binding` | 422 | Unknown carrier principal or invalid S/PRI order identifier |
| <a id="carrier.conflict"></a>`carrier.conflict` | 409 | Incompatible binding, out-of-order milestone or conflicting service date |
| <a id="carrier.message"></a>`carrier.message` | 422 | Unsupported payload. Send the operation body as `application/xml` (other media types: 415) |

### Mobile usage

| Code | Result | Operator action |
|---|---|---|
| <a id="mobile.roaming-control"></a>`mobile.roaming-control` | 409 | A serving-network control conflicts with its earlier approval or starts before its approval date. |
| <a id="mobile.coverage-conflict"></a>`mobile.coverage-conflict` | 409 | A different completion receipt already covers this subscription and service day. Check the source controls. |
| <a id="mobile.usage-held"></a>`mobile.usage-held` | Billing held | Review the affected account’s held mobile measurements before sealing the usage period. |
| <a id="mobile.warning-conflict"></a>`mobile.warning-conflict` | 409 | Compare the delivery reference and outcome with the warning’s recorded attempts before retrying. |

### Accounting refusals

| Code | HTTP | Operator action |
|---|---|---|
| `bank.body` | 400 or 413 | Send readable UTF-8 XML within the 2 MiB limit. |
| `bank.invalid` | 422 | Check the message version, individual EUR amount, booking date and bank reference. |
| `bank.account` | 422 | Select the statement for the configured receiving IBAN. |
| `bank.conflict` | 409 | Compare both bank records for the same account-servicer reference. The import rolled back. |
| `booking.invalid` | 422 | Inspect the staged invoice booking, including balanced legs and document identity. |
| `booking.conflict` | 409 | Reconcile the conflicting document identity with the producer. |
| `booking.original-pending` | 503 | billd retries the credit after accounting receives its original invoice. |
| <a id="outage.asserted-money"></a>`outage.asserted-money` | 422 | Submit timing and service evidence for the managed incident. Finance supplies the posting. |
| <a id="outage.invalid"></a>`outage.invalid` | 422 | Check the report and repair timestamps, review evidence and settlement basis. |
| <a id="outage.conflict"></a>`outage.conflict` | 409 | Reopen the case and inspect the current evidence revision or original request. |
| <a id="outage.invalid-credit"></a>`outage.invalid-credit` | 422 | Verify the positive award, approval date and outage rule. |
| <a id="outage.credit-refused"></a>`outage.credit-refused` | 409 | Compare the frozen award with the retained accounting record before retrying. |
| <a id="outage.credit-conflict"></a>`outage.credit-conflict` | 409 | A different booking exists for this incident |
| <a id="appointment.invalid-credit"></a>`appointment.invalid-credit` | 422 | Check the approved amount, date and rule in the case record. |
| <a id="appointment.credit-conflict"></a>`appointment.credit-conflict` | 409 | Compare the existing journal receipt with the approved case. A case can fund one credit. |
| <a id="migration.pending"></a>`migration.pending` | 503 | The opening journal is being reconciled; resume the approved cutover first |
| <a id="appointment.credit-refused"></a>`appointment.credit-refused` | 409 | accountingd refused the approval; reconcile the case with its journal receipt |

### Proposals and prepaid

| Code | Result | Operator action |
|---|---|---|
| <a id="agent.contact-not-found"></a>`agent.contact-not-found` | 404 | Check the account scope and open the contact first. |
| <a id="agent.customer-confirmation"></a>`agent.customer-confirmation` | 403 | Use the credential of the customer who received the answer. |
| <a id="agent.answer-mismatch"></a>`agent.answer-mismatch` | 422 | Confirm the retained answer for this contact. |
| <a id="agent.contact-open"></a>`agent.contact-open` | 422 | Only a confirmed contact can be reopened. |
| <a id="agent.invalid"></a>`agent.invalid` | 422 | Check the proposed effect, reason and evidence. |
| <a id="agent.stale"></a>`agent.stale` | 409 | Refresh the source and submit a new proposal. |
| <a id="agent.unavailable"></a>`agent.unavailable` | 503 | Retry when the source service is available. |
| <a id="agent.proposal-conflict"></a>`agent.proposal-conflict` | 409 | Reuse a proposal ID only for the original request. |
| <a id="agent.already-decided"></a>`agent.already-decided` | 409 | Read the recorded decision and receipt. |
| <a id="agent.command-conflict"></a>`agent.command-conflict` | 409 | Reconcile the command with the retained execution. |
| <a id="agent.credit-stale"></a>`agent.credit-stale` | 409 | Check the remaining invoice and line amounts. |
| <a id="agent.switch-stale"></a>`agent.switch-stale` | 409 | Refresh the subscription and quote before review. |
| <a id="prepaid.online-budget"></a>`prepaid.online-budget` | 409 | Recheck available funds, monthly headroom and outstanding holds. |
| <a id="prepaid.online-conflict"></a>`prepaid.online-conflict` | 409 | Compare the posting identity, revisions and original receipt. |
| <a id="prepaid.invalid"></a>`prepaid.invalid` | 422 | Check identifiers, EUR cents, service month, effective date and required reason. |
| <a id="prepaid.not-found"></a>`prepaid.not-found` | 404 | Check the wallet account and the portal credential mapped to it. |
| <a id="prepaid.conflict"></a>`prepaid.conflict` | 409 | The command differs from its receipt or enrollment; verify the settlement reference |
| <a id="prepaid.revision"></a>`prepaid.revision` | 409 | Deliver the missing predecessor for this subscription and service month, then replay. |
| <a id="prepaid.ineligible"></a>`prepaid.ineligible` | 409 | Verify that the account owns every active subscription and the enrollment window is open. |
| <a id="prepaid.future"></a>`prepaid.future` | 422 | Verify the service date against the configured business date. |
| <a id="prepaid.amount"></a>`prepaid.amount` | 422 | Review the cumulative rated charge and its EUR cent range. |
| <a id="prepaid.pending"></a>`prepaid.pending` | Billing held | Resolve pending enrollment or charge delivery and repeat the billing pass. |
| <a id="prepaid.stale-proposal"></a>`prepaid.stale-proposal` | 409 | Poll again and apply the latest revision for the account. |
| <a id="prepaid.confirmed-proposal"></a>`prepaid.confirmed-proposal` | 409 | The network already confirmed this revision |
| <a id="prepaid.dispute-conflict"></a>`prepaid.dispute-conflict` | 409 | Reconcile the dispute identifier with the account that first reported it. |
| <a id="prepaid.invalid-month"></a>`prepaid.invalid-month` | 422 | Request the first calendar day of a current or past Berlin business month. |

### Appointment cases

| Code | HTTP | Meaning |
|---|---|---|
| <a id="appointment.conflict"></a>`appointment.conflict` | 409 | The visit binding, report identity or proposed decision conflicts with the recorded evidence. |
| <a id="appointment.dataschema"></a>`appointment.dataschema` | 422 | Send `dataschema` `urn:open-utility-stack:appointment:1` with `appointment@1` data. |
| <a id="appointment.ineligible"></a>`appointment.ineligible` | 422 | The workflow covers consumer contracts with a verified fixed monthly fee. |
| <a id="appointment.invalid"></a>`appointment.invalid` | 422 | Check the binding, tariff reference, or the `appointment@1` member the pointer names. |
| <a id="appointment.sender"></a>`appointment.sender` | 403 | The reporting credential is assigned to a different visit. |
| <a id="appointment.sequence"></a>`appointment.sequence` | 422 | `sequence` is 1 to 32 digits, zero-padded to one width per `client_reference`. |
| <a id="appointment.subject"></a>`appointment.subject` | 422 | `subject` and `data.client_reference` must both be the case ID in the path. |
| <a id="appointment.zone"></a>`appointment.zone` | 422 | Give the visit day in `Europe/Berlin`. |

### Online charging

| Code | HTTP | Operator action |
|---|---|---|
| <a id="charging.invalid"></a>`charging.invalid` | 422 | Check the unit type, group, container and sequence fields. |
| <a id="charging.binding"></a>`charging.binding` | 409 | Verify the named gateway and subscription mapping. |
| <a id="charging.sequence"></a>`charging.sequence` | 409 | Compare the sequence and body with the retained invocation. |
| <a id="charging.tariff"></a>`charging.tariff` | 409 | Check the pinned price book and effective service period. |
| <a id="charging.ineligible"></a>`charging.ineligible` | 409 | Check enrollment, current subscription status and ownership of the service month. |
| <a id="charging.budget"></a>`charging.budget` | 409 | Refresh wallet headroom and outstanding holds. |
| <a id="charging.quota"></a>`charging.quota` | 403 | Honor the refusal and inspect the wallet or session discrepancy. |
| <a id="charging.unavailable"></a>`charging.unavailable` | 503 | Retry the original invocation when the peer is available. |

### Customer portal

| Code | HTTP | Customer or operator action |
|---|---|---|
| <a id="method-not-allowed"></a>`method-not-allowed` | 405 | Use the HTTP method declared for the resource. |
| <a id="portal.account-mismatch"></a>`portal.account-mismatch` | 403 | Correct the customer credential mapping at the two owners before retrying. |
| <a id="portal.unavailable"></a>`portal.unavailable` | 503 | Retry the customer resource after the relevant source recovers. |
| <a id="portal.invalid"></a>`portal.invalid` | 422 | Use the operation and parameters in the portal OpenAPI contract. |
| <a id="auth.required"></a>`auth.required` | 401 | Sign in or supply the bearer for the current account. |
| <a id="selfcare.invalid"></a>`selfcare.invalid` | 422 | Check the invoice line, reason, plan, date, financial evidence or reviewed contract. |
| <a id="selfcare.conflict"></a>`selfcare.conflict` | 409 | Use the retained receipt identifier only for an identical submission. |
| <a id="selfcare.busy"></a>`selfcare.busy` | 429 | Retry verification after a short wait. |
| <a id="selfcare.replay-format"></a>`selfcare.replay-format` | 422 | Open the original document or request a supported replay format. |
| <a id="selfcare.intake-limit"></a>`selfcare.intake-limit` | 429 | Retry after the ten-minute intake window; an identical accepted submission still returns its receipt |
