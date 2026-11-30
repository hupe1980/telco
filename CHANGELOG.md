# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [Semantic Versioning](https://semver.org/) (pre-1.0: minor versions may break).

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
