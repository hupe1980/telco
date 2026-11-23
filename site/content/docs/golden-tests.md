+++
title = "Golden tests"
description = "A tariff author's statement of the bill lines a case must produce — checked on every change, failing on the first cent."
weight = 60
+++

A price book carries its own tests. A golden test names a plan, a contract start (and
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

Tests do not change the book hash: adding a test never changes what a charge cites.

Write a test for every promise the product team made: the first month of a mid-month
start, the month a promotion ends, a contract that ends on the 15th, the flat and what
is outside it.

From code, `run_golden(&book)` returns one result per test:

```rust
# let book = telco::compile(&[("book.toml".to_owned(), br#"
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
for result in telco::run_golden(&book) {
    assert!(result.passed, "{}: {:?}", result.name, result.diffs);
}
# Ok::<(), telco::Refusal>(())
```
