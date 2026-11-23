# 📡 telco

[![CI](https://github.com/hupe1980/telco/actions/workflows/ci.yml/badge.svg)](https://github.com/hupe1980/telco/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/telco.svg)](https://crates.io/crates/telco)
[![Docs.rs](https://docs.rs/telco/badge.svg)](https://docs.rs/telco)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#-license)

**A telecom BSS for operators in Germany, built from Rust crates — and a bill whose
every cent can say why.**

📖 **[Documentation →](https://hupe1980.github.io/telco)** ·
🦀 **[API reference →](https://docs.rs/telco)** ·
🧾 **[Event schemas →](schemas/events)** ·
🧪 **[Playground →](https://hupe1980.github.io/telco/playground/)** — the core in your browser

```bash
just demo        # Docker only: the estate, a year of bills, the Desk → http://localhost:9400
```

This repository grows into the business side of a telecom operator: catalogue,
contract, subscription, usage rating, the explainable bill, payments, statutory duties
and self-care. It starts with its core.

## 👀 See it

The bill the customer gets — every line with its „Warum?", the first bill explaining
itself, light and dark, 375 px, and one PDF that is PDF/UA-1 and PDF/A-3b:

| The page | Dark | Phone | PDF |
|---|---|---|---|
| [![A first bill: the amount, the date to pay, why it is higher](site/static/screenshots/bill-light.thumb.png)](site/static/screenshots/bill-light.png) | [![The same bill in dark mode](site/static/screenshots/bill-dark.thumb.png)](site/static/screenshots/bill-dark.png) | [![The bill at 375 px](site/static/screenshots/bill-phone.thumb.png)](site/static/screenshots/bill-phone.png) | [![Page one of the PDF](site/static/screenshots/bill-pdf.thumb.png)](site/static/screenshots/bill-pdf.png) |

The Desk, where an operator sees it all — and the services decide:

| Eingang | Konto | Rechnung | Preisbuch |
|---|---|---|---|
| [![Eingang: a held bill with its fix](site/static/screenshots/desk-eingang.thumb.png)](site/static/screenshots/desk-eingang.png) | [![An account: contract line, bills, timeline](site/static/screenshots/desk-konto.thumb.png)](site/static/screenshots/desk-konto.png) | [![A bill beside its facts](site/static/screenshots/desk-rechnung.thumb.png)](site/static/screenshots/desk-rechnung.png) | [![Two price-book versions compared](site/static/screenshots/desk-preisbuch.thumb.png)](site/static/screenshots/desk-preisbuch.png) |

Click any image for the full size. `just screenshots` makes them again.

## 📦 What is here today

telco is a toolkit. Embed the crates in your own system, run the services, or replace
any service with one you already own — a CRM, an ERP, a mediation system — behind the
same API and events. The crates are published; the services are reference
implementations built from them. Each service owns its schema, publishes its OpenAPI
document, its CloudEvents and read-only MCP tools, and a conformance kit holds a
replacement to the same boundary.

**Crates** — libraries you build on:

| Path | What |
|---|---|
| [`crates/telco`](crates/telco) | The rating core (published as [`telco`](https://crates.io/crates/telco)): a TOML price book with golden tests, a pure and deterministic `rate` function, bill-line totals with German VAT by gross extraction or net computation, a trace plus a German explanation on every charge, contract law (§ 56 TKG, § 309 BGB, §§ 187/188 BGB, TK-TransparenzV § 4) that computes termination and renewal dates with the rule that decided, and the bill document: § 62 TKG fields, „Warum?" per line, what changed, GiroCode or SEPA pre-notification, the objection date, and the renewal notice. |
| [`crates/telco-events`](crates/telco-events) | The events telco emits (published as [`telco-events`](https://crates.io/crates/telco-events)): one constant per `de.telco.*` type, the CloudEvents 1.0 envelope a subscriber reads, and the pattern matcher. No I/O. |
| [`crates/telco-render`](crates/telco-render) | The renderers (published as [`telco-render`](https://crates.io/crates/telco-render)): HTML (escaped by construction), the PDF via Typst in a sandbox, and the EN 16931 e-invoice via [`en16931`](https://crates.io/crates/en16931). |

**Services** — what you run:

| Path | What |
|---|---|
| [`services/contractd`](services/contractd) | Port 9401. Customers, billing accounts, contracts and subscriptions over PostgreSQL; the passes for renewal notices, renewals and contract ends on an injected clock; the § 56 renewal notice. Its events go, signed and in order, to every subscriber. **Replace it with your CRM.** |
| [`services/billd`](services/billd) | Port 9402. Billed from a copy of the contract facts it reads back from contractd (or your CRM): usage, monthly bills (advance charges, self-correcting the month before, usage in arrears; gapless numbers; Stornorechnungen), booking into a double-entry ledger; bills as accessible HTML, one PDF that is PDF/UA-1 and PDF/A-3b, and validated XRechnung or ZUGFeRD. |

**Tools and the rest:**

| Path | What |
|---|---|
| [`web/desk`](web/desk) | The Desk: the operator's screens over both services (React, typed from their OpenAPI documents). Eingang, Konten (with Neukunde: a signup beside the live quote), Rechnung, Zeitreise, Preisbuch, Webhooks. It shows; the services decide. Deployed behind an edge that holds the token ([Caddyfile](web/desk/Caddyfile)). |
| [`crates/telco-cli`](crates/telco-cli) | The `telco` command: `price check`, `price rate`, `price diff`, `price schema`, `demo` and `why`. |
| [`tools/telco-conformance`](tools/telco-conformance) | Holds a running contractd, billd or a replacement of either to the boundary: `just conformance contractd http://…`. |
| [`crates/telco-service`](crates/telco-service) | The unpublished scaffold the services are built from: named keys with roles, idempotency, problems, the clock, schemas and roles, facts and events, Standard Webhooks delivery and inbox, MCP. |
| [`pricebooks/`](pricebooks) | Three runnable sample books — fibre (gross), mobile with allowances and tiers (gross), business fibre (net) — each with golden tests. |
| [`site/`](site) | The documentation site (Zola). Every Rust example on it is compiled as a doctest. |
| [`xtask/`](xtask) | Repository guards with must-fail fixtures. |

## 🚀 Try it

**See it** — with Docker and nothing else:

```bash
just demo        # or: docker compose up --build -d   (the seeder plays the year once)
```

```text
› building and starting Postgres, contractd, billd and the Desk
› playing a year through the APIs
✓ 12 Monate, 26 Rechnungen, 1 Storno, 0 Cent Differenz. 1 Rechnung wartet auf eine E-Mail-Adresse — im Desk unter Eingang.
🎬 http://localhost:9400
```

One image runs both services; only the Desk's edge publishes a port, on 127.0.0.1.
`just demo-down` forgets it all.

**Work on it** — Rust, Node 22 and Docker:

```bash
just doctor      # what is missing, and how to fix it
just dev         # Postgres in Docker; contractd, billd and the Desk here, one log
just seed        # a year of bills
just listen      # every event as it happens: just listen bill contract.ended
```

```text
17:04:10 02.11.2027  bill.sealed           bill/…e5fefc50       billing_account=…1bb2981b kind=invoice number=RE-2027-000021
17:04:10 02.11.2027  bill.held             billing-account/…4670fc2a  code=bill.einvoice-invalid fix=invoice_email period=2027-11 rules=PEPPOL-EN16931-R010
```

**Try the core with nothing installed** — the [playground](https://hupe1980.github.io/telco/playground/) runs it as WebAssembly in your browser: edit a price book, see the bill, every „Warum?" and the golden tests, share a link.

**Install the command:**

```bash
cargo install telco-cli      # or a binary from the release, each with a build attestation
```

**Rate a plan** — the crate alone, no services:

```bash
cargo run -p telco-cli -- price check pricebooks/example-fibre
cargo run -p telco-cli -- price rate pricebooks/example-fibre --plan glasfaser-1000 \
    --start 2026-10-01 --period 2026-11 --usage pricebooks/example-fibre/usage-november.toml
```

```text
Glasfaser 1000                           49,99 €
  Monatspreis „Glasfaser 1000“ für November 2026: 49,99 €. Preisbuch 2026-11.
Aktionsrabatt (Monat 2 von 3)           −30,00 €
  „Aktionsrabatt“ im 2. von 3 Monaten ab Vertragsbeginn auf „Glasfaser 1000“. Preisbuch 2026-11.
Anrufe in Mobilfunknetze (13 Min.)        2,47 €
  „Anrufe in Mobilfunknetze“: 1 Vorgang, gemessen 12:34 Min., im 60/60-Takt gerundet auf 13 Min.; …
```

### For tariff authors

```bash
telco price diff pricebooks/example-fibre ../next/example-fibre   # who pays more, who less, by how much
telco price diff old new --format markdown                        # the same for a pull request
telco price schema > pricebooks/schema.json                       # completion and hover in your editor
```

### For integrators

**A shop sells in two calls.** `GET /quote?plan=example-fibre@2026-11/glasfaser-1000` on
billd answers „Erste Rechnung 96,10 €, danach 29,97 € im Monat, ab März 2027 59,97 €." —
from the same composition that will bill it. `POST /signups` on contractd takes the sale
(customer, account, contract, subscriptions) in one transaction, idempotent on your order
reference, with a probe that starts nothing; every event of the contract then carries
your reference as `orderref` ([Selling](https://hupe1980.github.io/telco/docs/selling/)).

```bash
telco price quote pricebooks/example-fibre --plan glasfaser-1000 --start 2026-12-05
```

Every event is a CloudEvent whose `data` has a published JSON Schema
([`schemas/events/`](schemas/events), also at `GET /event-types` and at each event's
`dataschema`); the whole contract is one AsyncAPI 3.0 document
([`schemas/asyncapi.json`](schemas/asyncapi.json)). Each integration gets its own named
key with a role, registers its own webhooks over the API (`POST /webhooks`: the secret
once, a test ping, a delivery log, replay), and may retry any `POST` safely with an
`Idempotency-Key`. In Rust, read an event typed and verify the webhook with the code that
signs it:

```rust,ignore
use telco_events::{CloudEvent, bill, webhook};

webhook::verify(&secrets, header, &body, now)?;           // Standard Webhooks
let event: CloudEvent = serde_json::from_slice(&body)?;
if let Ok(sealed) = event.data::<bill::Sealed>() {          // the type, or an error
    println!("{} sealed", sealed.number);
}
```

```bash
telco events list                     # every type, who emits it, what it means
telco events schema bill.held         # one schema
telco events asyncapi                 # the contract for code generators
telco listen --subscribe              # register a webhook here, print each signed delivery, remove it on Ctrl-C
telco listen --webhook 127.0.0.1:9199 --secret whsec_…   # rehearse your endpoint: signatures checked
```

## 🔬 Proof

Every claim is checked by a tool telco does not control, pinned by version and hash, on
every change — [what and how](https://hupe1980.github.io/telco/docs/proof/):

- **veraPDF** — every sample PDF is PDF/UA-1 and PDF/A-3b, also with the e-invoice embedded
- **KoSIT** (XRechnung 3.0.2) and **Mustang** — the XRechnung and ZUGFeRD e-invoices are valid
- **axe** — the bill page and every Desk screen, zero violations
- **byte parity** — [`samples/`](samples) render to the same SHA-256 on Linux, macOS, Windows and in WebAssembly

## 🧪 Development

[`just`](https://just.systems) runs everything CI runs:

```bash
just ci        # fmt, clippy, purity, tests, docs, guards, sample books, site, deny
just test      # tests, doctests and properties
just test-db   # both services against PostgreSQL (Docker), the conformance kit included
just dev       # Postgres in Docker; contractd 9401, billd 9402 and the Desk 5179 here, one log
just demo      # the same in Docker, seeded, on http://localhost:9400
just schemas   # regenerate schemas/events after a payload change
just samples   # the sample bills and their SHA-256; --check compares
just proof     # veraPDF, KoSIT, Mustang over the samples (Java and Docker)
just wasm      # the playground's module, held to the native build
just desk-check   # typecheck, lint, test, build, and the bundle and edge guards
just screenshots  # the README's and the docs' screenshots (needs just dev and just seed)
just demo-signup  # a customer on contractd, the bill from billd as HTML and PDF
just books     # check every sample price book
just site-serve
```

The rating core reads no clock, file, environment or network, contains no `unsafe` and
no floating point, and iterates only ordered collections. `just purity` fails the
build otherwise, and its own must-fail fixture proves it would.

**MSRV** Rust 1.94 (edition 2024), pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

## 🤝 Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) — the rules the guards hold · [SECURITY.md](SECURITY.md) — report privately · [CHANGELOG.md](CHANGELOG.md) · [AGENTS.md](AGENTS.md) for coding agents.

## 📄 License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
