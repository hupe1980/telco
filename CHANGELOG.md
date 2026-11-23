# Changelog

All notable changes, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[SemVer](https://semver.org). Before 1.0 a minor version may break.

## [0.1.0] — unreleased

The first release: a bill whose every cent can say why, from crates you embed or
services you run.

### The crates

- `telco`: TOML price books with golden tests; a pure, deterministic `rate`; German VAT
  by gross extraction or net computation; a trace and a German explanation on every
  charge; contract law (§ 56 TKG, § 309 BGB, §§ 187/188 BGB, TK-TransparenzV § 4); the
  bill document; `diff::books` and the book's JSON Schema.
- `telco-events`: one typed payload per event type under `de.telco.*`, the CloudEvents
  envelope with `dataschema`, `CloudEvent::data::<T>()`, the pattern matcher, the JSON
  Schema of every payload (`schema`), Standard Webhooks signing and verification
  (`webhook`); `expand` for type patterns; the webhook test ping `de.telco.test.ping`.
- `telco-render`: the bill as accessible HTML, one PDF that is PDF/UA-1 and PDF/A-3b,
  XRechnung and ZUGFeRD.

### The services

- `contractd`: customers, billing accounts, contracts and subscriptions with dated
  changes; renewal notices, renewals and endings on an injected clock; search.
- `billd`: bills from a projection of contract facts; holds with the field that fixes
  them; Stornorechnungen; the ledger; price books, their diff and golden tests.
- Both: OpenAPI, the event catalogue with schemas, read-only MCP, a signed and ordered
  webhook delivery, live and ready health, a conformance kit.
- Both: named API keys with a role (`operator`, `integration`, `read`) and event
  patterns (`TELCO_API_KEYS`, replacing the shared token); webhooks as an API — created
  by the integration itself, secret shown once, test ping, delivery log, replay, refused
  for non-public addresses (also after DNS); `Idempotency-Key` on every `POST`, per
  caller, 24 hours; every problem's `type` links to its documented row.

### Using it

- `just demo`: the estate, a year of bills and the Desk in one command.
- `just dev`: the same on your machine, one log; `just doctor` first.
- `telco`: `price check|rate|diff|schema`, `demo`, `why`, `listen` (with `--subscribe`),
  `events list|schema|asyncapi`; `--edge` reaches both services through the Desk's edge.
- The Desk: Eingang, Konten, Neukunde (the signup beside the live quote), Rechnung,
  Zeitreise, Preisbuch, Webhooks.
- Selling: `telco::quote` (the first bill, the next and each price step, from the
  composition that bills; `PlanRef` for `book@version/plan`), billd `GET /quote` and MCP
  `quote_plan`, `telco price quote`; contractd `POST /signups` — one transaction,
  idempotent on the order reference, a probe that starts nothing, refusals with a JSON
  `pointer`; the CloudEvents extension `orderref` on every event of a signed-up contract.
- `schemas/asyncapi.json`: the event contract as AsyncAPI 3.0.

[0.1.0]: https://github.com/hupe1980/telco/releases/tag/v0.1.0
