+++
title = "CLI reference"
description = "Check and compare price books, explain a bill line by line and grade explanation cases, inspect event schemas or listen for signed deliveries."
weight = 70

[extra]
topic = "Build and test tariffs"
+++

Install the CLI with `cargo install telco`, or from a checkout with `cargo install --path crates/telco`. Run `telco --help` for global options.

```text
telco price check <BOOK_DIR> [--json]
telco price rate  <BOOK_DIR> --plan <ID> --start <YYYY-MM-DD> [--end <YYYY-MM-DD>]
                  --period <YYYY-MM> [--usage <FILE.toml>] [--json]
telco price quote <BOOK_DIR> --plan <ID> --start <YYYY-MM-DD> [--json]
telco price diff  <OLD_DIR> <NEW_DIR> [--format text|json|markdown]
telco price schema
telco price test  <CASE.json> --book <BOOK_DIR> [--book <BOOK_DIR>…]
telco price test  --from-bill <BILL> [--url URL]                  # TELCO_TOKEN
telco price explain <CASE.json|DIR>… --book <BOOK_DIR> [--book <BOOK_DIR>…]
telco export <BILL> [--url URL]                                   # TELCO_TOKEN

telco evidence tariff-check <TARIFFS.json>
telco evidence prepare <REVIEW.json> <TARIFFS.json> --out <NEW_DIR>
telco evidence verify <PACK> --keyring <TRUSTED.gpg> --fingerprint <PRIMARY_FPR>

telco migration validate <PACKAGE.json>
telco migration shadow <PACKAGE.json>
telco migration verify <PACKAGE.json> <REPORT.json>
telco migration reconcile <PACKAGE.json> <REGISTER.json> [--details]

telco finance batches <YYYY-MM> --journal <JOURNAL> --adviser <NUMBER> --client <NUMBER>
                     [--url <ACCOUNTING_ORIGIN>] [--token-file <FILE>]
telco finance reconcile <RECEIPT.json> <IMPORTED.json>
telco finance review-month <REGISTER.json> <EVIDENCE_DIR>

telco dispatch review <SNAPSHOT.json> <SENDER.json>
telco complaints review <REGISTRY.json> <RETURN.json>…
telco complaints draft  <REGISTRY.json> <RETURN.json>… --reviewed <REVIEW_SHA256>

telco demo                    [--contractd URL] [--billd URL] [--accountingd URL] [--chargingd URL] [--usaged URL]
telco why <BILL_ID> [N]       [--json] [--url URL]                # TELCO_TOKEN
telco listen [--type T,…] [--filter JSON] [--json] [--all]        # TELCO_TOKEN
telco listen --webhook ADDR --secret S                            # TELCO_WEBHOOK_SECRET
telco listen --subscribe [--webhook ADDR]                         # registers, receives, removes
telco events list
telco events schema <TYPE> | --out DIR
telco events asyncapi

--edge URL   (TELCO_EDGE) reach operator services through the Desk’s edge
```

`finance batches` reads accountingd (`TELCO_ACCOUNTING_URL`) with a named finance key file (`TELCO_FINANCE_TOKEN_FILE`). `finance review-month`, `finance reconcile`, `evidence`, `migration`, `price` (except `--from-bill`) and `events` run offline. [Reconcile a DATEV import](@/docs/finance-export.md) · [Billing assurance](@/docs/billing-assurance.md) · [Migration guide](@/docs/migration.md)

Service commands reach contractd on `127.0.0.1:9401` and billd on `127.0.0.1:9402`
(`just dev`); `--edge http://localhost:9400` goes through the Desk's edge (`just demo`).
`NO_COLOR` turns colour off.

## check

Compiles the book and runs its golden tests.

```text
$ telco price check pricebooks/example-fibre
example-fibre 2026-11  sha256:fe9fd12f8962…  1 plan · 9 tests
  ✓ ending-mid-month
  ✓ first-month
  …
all 9 passed
```

Exit codes: `0` all passed, `1` a test failed, `2` the book was refused. A refusal
names the file, line and column, and a fix:

```text
error[book.unknown-key]: unknown key „recuring“
  --> plans/glasfaser-1000.toml:4:9
  = fix: did you mean „recurring“?
```

## rate

Rates one plan for one month and prints the lines, their explanations and the VAT
breakdown. The usage file has a golden test's shape:

```toml
usage = [
  { id = "c1", kind = "calls-mobile", date = "2026-11-12", quantity = 754 },
  { id = "c2", kind = "calls-landline", date = "2026-11-13", quantity = 1260 },
]
```

`--json` prints every charge, its trace and the totals.

## quote

What a plan costs from a start day: the first bill (with one-off charges), the next, and
every later price step, each line with its „Warum?", then one sentence:

```text
$ telco price quote pricebooks/example-fibre --plan glasfaser-1000 --start 2026-12-05
…
Erste Rechnung 96,10 €, danach 29,97 € im Monat, ab März 2027 59,97 €.
```

It is the composition a seal runs. `--json` prints what billd's `GET /quote` answers
([Selling](@/docs/selling.md)).

## diff

`telco price diff <old> <new>` rates every plan for a regular month (the seventh month of
a contract) and every golden test of the new book under both versions, largest change
first.

```text
$ telco price diff pricebooks/example-fibre ../next/example-fibre
Preisbuch example-fibre@2026-11 → example-fibre@2026-12

  Fall                                        Monat     vorher    nachher  Differenz
  Glasfaser 1000 · regulärer Monat          2027-05    59,97 €    62,97 €    +3,00 €
  second-month (Glasfaser 1000)             2026-11    32,44 €    35,44 €    +3,00 €
  first-month (Glasfaser 1000)              2026-10    85,47 €    87,02 €    +1,55 €
  Glasfaser 2000 · regulärer Monat          2027-05    69,97 €    69,97 €    ±0,00 €

3 Fälle teurer.
```

`--format markdown` prints the same as a table for a pull request (unchanged cases
counted, not listed); `--format json` as one document with exact amounts. A plan only
in one book is marked as added or removed; a scenario one book refuses shows the refusal
code instead of an amount.

## schema

`telco price schema` prints the JSON Schema (draft 2020-12) of a book file with a
description for every key. The sample books name it on their first line, so TOML language
servers such as Taplo and Tombi complete and check keys:

```toml
#:schema ../../schema.json
[plan.glasfaser-1000]
name = "Glasfaser 1000"
```

A test keeps `pricebooks/schema.json` equal to the generated schema.

## demo

`telco demo` plays a year through running services on a test clock: signups, a plan
change, usage, an ending, a Stornorechnung, and a public authority without an invoice
email whose first bill waits in the Desk's Eingang. It then checks that lines sum to each
bill, numbers rise, a Stornorechnung negates its bill, no month is billed twice and the
ledger's receivable equals the bills.

```text
$ just seed        # = TELCO_TOKEN=dev-token-0123456789 telco demo
✓ 12 Monate, 26 Rechnungen, 1 Storno, 0 Cent Differenz. 1 Rechnung wartet auf eine E-Mail-Adresse — im Desk unter Eingang.
```

It exits 1 naming each broken invariant, and refuses a service on the system clock
before writing anything.

## export and price test

`telco export BILL` and `telco price test --from-bill BILL` write an invoice’s JSON rating case (by number or UUID) to standard output; `telco price test CASE --book DIR` replays it offline. [Replay a sealed invoice](@/docs/golden-tests.md#turn-a-sealed-invoice-into-a-regression-test)

## why

`telco why <bill-id> [n]` asks billd why each line of a sealed bill, or line n, costs
what it costs. A line marked ✓ was recomputed from its retained rating facts and pinned
price book, and each claim names its evidence after ↳. A line marked ? says what is
missing. `--json` prints billd's explanation unchanged.

```text
$ TELCO_TOKEN=dev-token-0123456789 telco why 01a1f7c8-… 1
Rechnung RE-2026-000001

   1  Glasfaser 1000                                   43,54 €  ✓ nachgerechnet
      „Glasfaser 1000“ kostet 43,54 € laut Preisbuch 2026-11.
      ↳ Tarif example-fibre@2026-11 · plan.glasfaser-1000.recurring.base
      Anteilig für 27 von 31 Tagen (05.10.2026–31.10.2026), weil der Vertrag am 05.10.2026 beginnt.
      ↳ Vertragsbeginn 05.10.2026
```

## price explain

`telco price explain <case|dir>… --book DIR` grades explanation cases offline: each case's
bill is explained again and compared with its expected briefing. A missing or invented
claim, a wrong value or a missing citation fails the case; the command exits 1 if any
case fails. A case file is at most 4 MiB. [Charge explanations](@/docs/explanations.md#test-the-explanations-with-your-own-cases)

## listen

`telco listen` follows the contract, billing and usage feeds and prints one line per
event; `--type bill,contract.ended` filters (a bare aggregate means all its types),
`--filter '[{"exact":{"subject":"contract/…"}}]'` takes any Subscriptions API filter,
`--json` prints the envelopes, `--all` starts from the beginning. With
`--webhook 127.0.0.1:9199 --secret whsec_…` it receives deliveries and checks each
signature. `--subscribe` registers a webhook on contractd and billd pointing at the
listener (default `127.0.0.1:9199`), prints every signed delivery and removes the webhook
on Ctrl-C. The services must reach the address; production accepts only public `https`
URLs. See [Events](@/docs/events.md#watching-them) and
[Webhooks](@/docs/webhooks.md).

## events

`telco events list` prints every type with its source and meaning; `telco events schema
bill.held` prints one type's JSON Schema; `--out schemas/events/v1` writes all of them
(`just schemas`), as committed in the repository. `telco events asyncapi` prints the
whole contract as one AsyncAPI 3.0 document (`schemas/asyncapi.json`).

## dispatch

Use `telco dispatch review snapshot.json sender.json` to find missing or conflicting invoice handoffs in a closed seal month. [Reconcile invoice dispatch](@/docs/invoice-dispatch.md)

## complaints

Run `telco complaints review registry.json crm.json portal.json` to check the sources behind a reporting interval. A complete review gives the fingerprint for `telco complaints draft`. [Complaint procedure](@/docs/complaint-procedure.md)
