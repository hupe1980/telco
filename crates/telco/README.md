# telco

The `telco` command: check tariffs offline, replay and explain invoices, reconcile finance, dispatch and migration evidence, and inspect a running telco estate.

```bash
cargo install telco                  # from crates.io
cargo install --path crates/telco    # from a checkout
telco price check pricebooks/example-fibre
```

Exit codes: `0` success, `1` a check failed or found outstanding work, `2` the input was refused. `NO_COLOR` turns colour off. [CLI guide](https://hupe1980.github.io/telco/docs/cli/)

## Tariffs

```bash
telco price check pricebooks/example-fibre                 # compile, run the golden tests
telco price rate  pricebooks/example-fibre --plan glasfaser-1000 --start 2026-10-01 --period 2026-11
telco price diff  old/example-fibre new/example-fibre      # who pays more, who less, by how much
telco price test  samples/replay/fibre.json --book pricebooks/example-fibre
telco price explain samples/explain --book pricebooks/example-fibre   # grade explanation cases
telco price schema > pricebooks/schema.json                # completion and hover in the editor
```

A TOML test downloaded from the tariff playground belongs in the book's `tests/` directory. [Golden tests](https://hupe1980.github.io/telco/docs/golden-tests/)

## Finance

```bash
telco finance batches 2026-11 --journal telco.local/books --adviser 12345 --client 1234 \
  --url https://accounting.example.org --token-file /run/secrets/finance
telco finance reconcile samples/finance/receipt.json samples/finance/imported.json
telco finance review-month register.json evidence > review.json
```

`batches` lists a month's issued DATEV batches from accountingd in issuance order (or set `TELCO_ACCOUNTING_URL` and `TELCO_FINANCE_TOKEN_FILE`). `review-month` expects original receipts in `evidence/receipts/<uuid>.json` and the adviser's extracts in `evidence/imports/<uuid>.json`. [DATEV export and reconciliation](https://hupe1980.github.io/telco/docs/finance-export/)

## Assurance, dispatch, complaints and migration

```bash
telco evidence tariff-check samples/assurance/tariffs.json
telco evidence prepare samples/assurance/review.json samples/assurance/tariffs.json --out review-pack
telco dispatch review samples/dispatch/snapshot.json samples/dispatch/sender.json
telco complaints review samples/complaints/registry.json samples/complaints/crm.json samples/complaints/portal.json
telco migration validate  samples/migration/package.json
telco migration shadow    samples/migration/package.json > shadow.json
telco migration verify    samples/migration/package.json shadow.json
telco migration reconcile samples/migration/package.json samples/migration/register.json > control.json
```

[Billing assurance](https://hupe1980.github.io/telco/docs/billing-assurance/) · [Dispatch](https://hupe1980.github.io/telco/docs/invoice-dispatch/) · [Complaint procedure](https://hupe1980.github.io/telco/docs/complaint-procedure/) · [Migration](https://hupe1980.github.io/telco/docs/migration/)

## A running estate

Against `just dev`, or `just demo` with `--edge http://localhost:9400`. The token comes from `TELCO_TOKEN` and is never printed.

```bash
telco demo                      # play a year through the APIs and check every cent adds up
telco export RE-2026-000002 > invoice.replay.json
telco why <bill-id> [line]      # why each line costs what it costs, with evidence
telco listen [--type bill]      # every event as it happens; --filter, --webhook
telco events list               # event types and their producers
telco events schema bill.held   # a payload's JSON Schema
telco events asyncapi           # the AsyncAPI document
```
