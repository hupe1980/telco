# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [Semantic Versioning](https://semver.org/) (pre-1.0: minor versions may break).

## 0.8.0 — 2026-12-22

For konto 0.21, which takes a person's name in one piece. Recreate a local database with
`just db-reset`.

### Changed

- `account-holder@1` sends a person's whole name as `full_name`, as telco keeps it.
- An invoice by e-mail states the day the address was given as `delivery.consented_on`, the
  customer's consent (§ 14 Abs. 1 UStG). contractd keeps it as `invoice_email_since`; the
  Desk shows it beside the address.
- konto 0.21 in `just dev` and `just demo`.

## 0.7.0 — 2026-12-22

For konto 0.20, which states `payment-outcome@1` and sends a business no paper alone.

### Added

- `just topup`, run by `just demo`: a bank transfer tops up a prepaid balance through konto,
  and the bank returns it as fraud (`FRAD`); the balance is back at zero and says why.
- `telco_core::delivery`: whether a business can receive its e-invoice (PEPPOL, Leitweg-ID,
  e-mail).

### Changed

- contractd refuses a business account in Germany without an invoice e-mail, a PEPPOL id or
  a Leitweg-ID (`account.einvoice-route-missing`); the Desk asks for the e-mail of a business.
- billd registers a new balance's payment reference with the account system at once, not at
  the next hourly pass.
- konto 0.20 in `just dev` and `just demo`; shared design 0701943357d9.

## 0.6.1 — 2026-12-22

### Fixed

- konto 0.19 refused the holder sent with `full_name`, so no month reached it. A person's
  whole name goes as `family_name` again until konto takes `full_name`.
- `just demo` and `just invoices` wait up to two minutes for months still on their way to konto.

## 0.6.0 — 2026-12-22

A hard cut: prepaid top-ups need an account system that states `payment-outcome@1` on its feed.

### Changed

- billd reads top-ups and their returns only from `payment-outcome@1`, selected by its
  `dataschema`; konto's own `de.konto.payment.*` events and `GET /payments/{id}` are no
  longer used. A top-up counts only for the balance's own contract, in euro, to the cent and
  under its registered RF reference.
- A return names its ISO 20022 reason in German on the customer's statement and in the Desk.
- `account-holder@1` sends a person's whole name as `full_name`.
- Shared design 31dab65b844a. The customer kit loads `tokens.css` and no longer styles the
  host page; `check-design` refuses a kit stylesheet that does.
- The vendored `rated-charge@1` carries `gross_amount`; the local patch is gone.

## 0.5.0 — 2026-12-21

A hard cut: telco rates, explains every line and hands each closed month to the account
system (konto 0.19 or later), which issues the invoice, keeps the account and collects the
money. Recreate a local database with `just db-reset`.
[Connect the account system](https://hupe1980.github.io/telco/docs/account-system/)

### Added

- billd hands each closed month over as signed `rated-charge@1` and `bill-section@1` events
  (corrections, reviewed credits, compensations and used prepaid credit included) and states
  each invoice recipient as `account-holder@1`. `GET /handoffs`, `GET /bills/{id}/handoff`
  and `POST /handoffs/{id}/retry`; the Desk shows each handover and resends a refused one.
- `just dev` and `just demo` start konto; `just invoices` has it issue the demo year's
  invoices and compares every account with telco to the cent.
- chargingd keeps the prepaid balance. A transfer with the balance's RF reference tops it up
  by itself, a payment the account system takes back leaves it by itself, and a top-up pays
  prepaid use only. `GET` and `PUT /prepaid/settlements`.
- Desk: a palette on Ctrl/⌘ K, `g` plus a letter per area, `/` to search, `?` for the keys;
  a component gallery at `/dev/gallery`; **Warum?** keeps its state in the address
  (`?warum=1`).
- `GET /events?subjects=…` on every feed: the history of 1 to 50 objects.
- Dark mode for the customer portal, the verification page and the cancellation pages; the
  browser suites check contrast and reflow on every consumer page, light and dark.
- `just design` refreshes the shared design files; `check-design` refuses an edited copy and
  raw colours, durations, font sizes and accessible names in components.

### Changed

- **Breaking:** billd needs the account system's address, sender secret and token in
  production. In development it starts without them and handovers wait.
- **Breaking:** a closed month is numbered `UE-…`; the invoice number is the account
  system's. The Desk's route is `/abrechnungen/{id}`.
- **Breaking:** problem code `ledger.unavailable` is `prepaid.unavailable`.
- **Breaking:** the self-care kit takes its look from `stack.css` and `icons.svg`; set
  `--accent` and `--text-on-accent` instead of `--sc-*`.
- Consumer lines are handed over with VAT (`gross_amount`): the invoice shows the contract
  price to the cent.
- A migration package carries customers, contracts and the last billed month; open items,
  bank details and number series move with the account system's import.
- Data volumes in GB on letters, the meter and warnings; a closed month is named by its
  month in the portal and the mailbox.
- Every state is a word, an icon and a tint; a reply draft is marked as unchecked.
- `agentplane` 0.66, `billing` 0.21, `sepa` 0.12, `cloudevents-kit` 0.3.
- Contributions come under the [Platform Contributor License Agreement](CLA.md).

### Removed

- **Breaking:** accountingd: receivables, payments, bank import, direct debits, bank
  details, dunning and the DATEV export.
- **Breaking:** telco's own invoice: HTML, PDF, XRechnung and ZUGFeRD, credit notes and
  cancellations, the TMF678 bills, `de.telco.bill.credited` and the invoice renderer in
  `telco-render`. Letters and itemised call lists stay.
- **Breaking:** the `telco finance` commands.

### Fixed

- Desk: an account's **Verlauf** shows its events again (broken since 0.3.0), each with a
  German name.
- `GET /billing-accounts/{id}/bills` answers in the order the months were closed.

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
