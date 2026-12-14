# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [Semantic Versioning](https://semver.org/) (pre-1.0: minor versions may break).

## 0.4.0 — 2026-12-14

A hard cut for bill investigation: rules explain, agentd only drafts.

### Added

- `GET /bills/{id}/explanation`: each line of a sealed bill is recomputed from its
  retained rating facts and pinned price book, and its claims (price, proration,
  discount, last discount month, one-off, usage, correction) cite their tariff rule,
  contract date, usage records or previous charges. A line that cannot be proven names
  what is missing. [Charge explanations](https://hupe1980.github.io/telco/docs/explanations/)
- `GET /bills/{id}/comparison`: each change since the previous bill gets a cause decided
  by rules, or `open`.
- `telco why` prints claims and evidence per line (`--json`); `telco price explain`
  grades explanation cases offline. 14 cases ship in `samples/explain`.
- Desk: **Positionen** with **Warum?** on every line, **Änderung zum Vormonat** with
  causes, and an optional reply draft.
- The site has a German home page (`/de/`).

### Changed

- **Breaking:** agentd drafts replies (`/drafts/{bill}/{line}`): it words a confirmed
  line, and a draft with a number the explanation lacks is withheld.
  `/investigations/{bill}` is removed.
- **Breaking:** the billd role `investigator` is `drafter` and reads only explanations;
  `/bills/{id}/investigation-evidence` and `TELCO_INVESTIGATION_BOOKS` are removed;
  `just investigator-check` is `just draft-check`.
- `rutmf` 0.4, `agentplane` 0.63.

## 0.3.0 — 2026-12-07

A hard cut: recreate a local database with `just db-reset`, and update subscribers,
keys and `TELCO_SUBSCRIBER_*` configuration as below.

### Added

- `telco-service` is published: build your own service with telco's keys, problems,
  outbox, feed, Standard Webhooks delivery and inbox, probes and metrics. Guide and
  example service: [Build a service](https://hupe1980.github.io/telco/docs/build-a-service/).
- CloudEvents Subscriptions API filters (`exact`, `prefix`, `suffix`, `all`, `any`,
  `not`, `sql`) on the feed (`?filter=`), on webhooks (`filters`) and on configured
  subscribers (`TELCO_SUBSCRIBER_<NAME>_FILTERS`).
- `telco listen --filter`; `--type` takes a full type or a prefix.
- `appointment@1` evidence takes `sequence`; contractd decides each case in the
  sender's sequence order, not in recording order (`422 appointment.sequence`).
- Structured logs with `LOG_FORMAT=json` (the default in the image); `RUST_LOG` filters.

### Changed

- **Breaking:** `telco-events` without features is the `no_std` catalogue (`find`, `all`,
  `SCHEMA_BASE`); `serde` adds the payloads, `envelope` builds and opens envelopes through
  `cloudevents-kit`. `CloudEvent`, `envelope()`, `describe`, `dataschema` and the
  `*` pattern matcher are gone.
- **Breaking:** webhooks take `filters` instead of `types`; a key's scope (the fourth
  field of `TELCO_API_KEYS`) lists full types or prefixes ending in `.`, and `*` is refused.
- **Breaking:** signing and verification use the `standardwebhooks` crate; the
  `telco_events::webhook` module is removed.
- **Breaking:** metrics are `telco_http_server_requests_total` and
  `telco_http_server_request_duration_seconds`; `TELCO_LOG` is now `RUST_LOG`.
- The role contracts (`erasure@1`, `order@1`, `product-lifecycle@1`) live in contractd;
  the published crates name no external stack.
- Built on `billing` 0.20, `en16931` 0.13 and `agentplane` 0.62.

## 0.2.0 — 2026-12-04

Recreate a local database with `just db-reset`: the schemas of contractd, billd and the ledger changed.

### Added

- Erasure (Art. 17 GDPR): contractd's `POST /customers/{id}/erasure` clears a former customer's personal data, keeps an append-only record and emits `de.telco.customer.erased` (`erasure@1`); billd's copy follows. The Desk has **Kunde löschen**.
- contractd's `POST /inbox` takes signed events from other systems (`TELCO_CONTRACTD_INBOX_<SENDER>`); an `erasure@1` is answered with `de.telco.erasure.confirmed`.
- contractd emits the open-utility-stack role contracts `order@1` (`de.telco.order.changed`) and `product-lifecycle@1` (`de.telco.product.changed`); the AsyncAPI document and `GET /event-types` list them.
- Event provenance: `correlationid`, `causationid`, `authtype` and `authid` on events a command or an inbound delivery caused; requests take and echo `Correlation-Id`.
- `TELCO_SOURCE` names the tenant: events carry `<TELCO_SOURCE>/<service>` as `source`.
- An operations listener on every daemon (`TELCO_OPS_LISTEN`, default public port + 100) with `/livez`, `/readyz` and OpenMetrics `/metrics`.
- contractd's authenticated `GET /status`: business date, clock and subscriber backlog.
- `appointment@1` call-offs (`status` `cancelled`) are accepted and decided under § 58 Abs. 4 TKG; the Desk and the portal show „Termin abgesagt".
- `telco_core::money::minor_units` and `vat_on_net`; prepaid, online charging and the tariff check refuse a fraction of a cent instead of truncating it.

### Changed

- **Breaking:** the event envelope. `sequence` is gone; subscribers de-duplicate on `source` and `id` and order by `partitionkey`, and a feed reader pages with the page's `next`. Every event carries `dataschema`, `partitionkey` (except `erasure@1`), `dataclassification`, `dataregulation` and `datacategory`.
- **Breaking:** `telco_events::CloudEvent`: `id` is a `String` (up to 256 characters), `subject` and `partitionkey` are optional, `dataschema` is required, `sequence` is removed, and the classification and provenance attributes are added. An envelope without `businessdate` reads as empty.
- **Breaking:** event schemas moved to `schemas/events/v1/`, and `dataschema` points there.
- **Breaking:** an inbox refuses an event without a known `dataclassification` (`422 inbox.classification`), and the same `source` and `id` from another sender (`409 inbox.conflict`).
- **Breaking:** the ledger schema is `doubleentry/4`; an existing local ledger is refused.
- Built on `billing` 0.18 and `doubleentry` 0.11: each period seal commits to its entries, and a sealed period's bookings read proves them.
- Net-book VAT per rate comes from `billing` (`round(net × r / 100)`); migration shadow runs use the same calculation.
- The OpenAPI `CloudEvent` schemas of contractd, billd and usaged match the envelope telco sends.

### Removed

- **Breaking:** `/health`, `/health/live` and `/health/ready` on the public ports; use the operations listener. `<service> healthcheck` asks its `/readyz`.

## 0.1.0 — 2026-11-30

First release. Crates on crates.io, service images `ghcr.io/hupe1980/telco`, `telco-desk` and `telco-selfcare` with provenance and SBOM, and attested `telco` binaries.

### Crates

- `telco-core`: TOML price books with executable golden tests, exact monthly rating with a trace and German explanation per charge, German contract dates (TKG, TK-TransparenzV) and the customer bill model.
- `telco-events`: one typed payload per `de.telco.*` CloudEvents type; optional JSON Schemas and Standard Webhooks verification.
- `telco-render`: accessible HTML, PDF/UA-1 + PDF/A-3b, XRechnung and ZUGFeRD (EN 16931, BT-91 masked debtor IBAN on direct debits).
- `telco`: the CLI (`cargo install telco`) for tariff checks and diffs, invoice replay and `why`, event listening and schemas, DATEV batch review, billing assurance packs, dispatch and complaint-procedure reviews, and migration rehearsal.

### Services

- `contractd` (9401): customers, contracts and subscriptions with signed, ordered events; signup, renewal, termination, carrier provisioning (S/PRI), outage and missed-appointment compensation, and the `/kuendigen` cancellation form.
- `billd` (9402): invoice sealing, credit notes, TMF678 partner reads, downloadable rating cases, dispatch snapshots and finance-close counts.
- `usaged` (9403): fixed-line CSV and JSON intake with switch receipts, invoice-linked itemisation and dispatch-based retention.
- `accountingd` (9404): double-entry journal, receivables, bank reconciliation, prepaid wallets and DATEV booking batches.
- `chargingd` (9405): online charging for mobile data and API calls (Nchf session subset).
- `portald` (9406): stateless, account-scoped customer API.
- `agentd` (9408, optional): billing investigator comparing consecutive fibre invoices; agent-proposed credits, tariff changes and dispute replies go through human review.

### Desk and customer kit

- The Desk: operator console with held-bill inbox, paginated customer search, quotes, proposals, outage and appointment cases, payments, webhooks, cutover review and price-book comparison.
- Fibre self-care web components for bills, objections, outage claims, plan previews and the mailbox.
- Tariff playground with downloadable TOML golden tests.

### Operations and integration

- Field evidence for missed appointments uses the open-utility-stack `appointment@1` profile (`dataschema` `urn:open-utility-stack:appointment:1`).
- Conformance kit for a CRM or billing replacement at the contractd and billd boundary.
- Quarantined recovery rehearsal, legacy import validation, shadow billing and cutover with register reconciliation.
- Built on `billing` 0.17, `doubleentry` 0.10 and `en16931` 0.11.
