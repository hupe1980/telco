+++
title = "Golden tests"
description = "Write golden tests in a price book: the bill lines and totals a case must produce, checked by telco price check on every change and failing on the first cent."
weight = 60

[extra]
topic = "Build and test tariffs"
+++

A golden test pins the bill lines a tariff must produce, and `telco price check` fails on the first differing cent. It lives in the price book and names a plan, a contract start (and
optionally end), a period, the usage, and the lines the bill must show — optionally
the totals.

```toml
[test.second-month]
plan   = "glasfaser-1000"
start  = "2026-10-01"
period = "2026-11"
usage  = [{ id = "c1", kind = "calls-mobile", date = "2026-11-12", quantity = 754 }]
lines  = [
  ["Glasfaser 1000", "49.99"],
  ["Telefon-Flat Festnetz", "4.99"],
  ["Router", "4.99"],
  ["Aktionsrabatt (Monat 2 von 3)", "-30.00"],
  ["Anrufe in Mobilfunknetze (13 Min.)", "2.47"],
]
totals = { gross = "32.44", vat = "5.18", net = "27.26" }
```

`telco price check` runs every test and fails on the first difference:

```text
  ✗ second-month
      line 5: expected „Anrufe in Mobilfunknetze (13 Min.)“ 2,48 €, got „Anrufe in Mobilfunknetze (13 Min.)“ 2,47 €
```

Tests do not change the book hash. Write one for every promise the product makes: a
mid-month start, the month a promotion ends, an ending on the 15th, the flat and what is
outside it.

From code, `run_golden(&book)` returns one result per test:

```rust
# let book = telco_core::compile(&[("book.toml".to_owned(), br#"
# [book]
# id = "g"
# version = "1"
# prices = "gross"
# currency = "EUR"
# [tax.standard]
# rates = [{ from = "2021-01-01", percent = "19" }]
# [plan.p]
# name = "P"
# tax = "standard"
# recurring.base = { label = "Basis", amount = "10.00" }
# [test.full]
# plan = "p"
# start = "2026-01-01"
# period = "2026-11"
# lines = [["Basis", "10.00"]]
# "#.to_vec())])?;
for result in telco_core::run_golden(&book) {
    assert!(result.passed, "{}: {:?}", result.name, result.diffs);
}
# Ok::<(), telco_core::Refusal>(())
```

## Keep a playground scenario

In the [tariff playground](@/playground.md), choose **Mobile → Over allowance**, then open **Tariff source & tests**. The preview charges €12.99 for the 26.5 GB example. Compare the expected lines and totals with the written tariff before adopting them.

Choose **Download TOML**. Save `mobile-over-allowance.toml` under `pricebooks/example-mobile/tests/` and run:

```sh
telco price check pricebooks/example-mobile
```

The file holds contract dates, usage IDs, quantities, ordered lines and totals, with the compiled tariff hash in a comment. Use synthetic records. If you edited a tariff file in the browser, make the same edit in the local book.

## Turn a sealed bill into a regression test

In the Desk, open a closed month and download **Tarifprüffall (JSON)**, or export it by number (`UE-…`) or UUID with an operator credential:

```sh
telco --edge http://localhost:9400 export UE-2026-000002 > bill.replay.json
telco price test bill.replay.json --book pricebooks/example-fibre
```

Offline, from a checkout:

```sh
telco price test samples/replay/fibre.json --book pricebooks/example-fibre
```

billd captures the inputs (here a 61-second call, its rounding and the previous month’s charges) at the seal; later plan changes leave the case intact. For a fixed-line month the export returns 410 once its first call record is purged; the month and its explanations remain. The verifier checks each compiled tariff hash, then compares charges, explanations, lines, VAT and totals. Supply one `--book DIR` per referenced version. A mismatch fails and names the first differing JSON field, such as `/totals/gross`, with both values.

Every closed month has a case. A case holds operational identifiers and usage history but no addresses or documents. Keep production cases with other operator records.
