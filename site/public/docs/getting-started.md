# Getting started

> Install the crate, compile a price book, rate a month and print the bill lines with their explanations.


**To see it first**, with Docker and nothing else: `just demo` starts both services and
the Desk, plays a year of bills and opens on <http://localhost:9400> — see
[the services](https://hupe1980.github.io/telco/docs/services.md#run-them). This page is the crate on its own.

Two things are worth knowing before the first line of code. The crate performs
**no I/O**: you hand it the bytes of the book files and the usage you already
have, and it hands back charges — there is no database, no clock and no network.
And it is **exact**: money is a decimal, quantities are integers, and a line is
rounded once.

```toml
[dependencies]
telco = "0.1"
time  = "0.3"
```

## A book, a month, a bill

```rust
use telco::{PeriodState, Subscription, UsageRecord, compile, rate, totals};
use time::macros::date;

let book = compile(&[(
    "book.toml".to_owned(),
    br#"
[book]
id = "example"
version = "2026-11"
prices = "gross"
currency = "EUR"

[tax.standard]
rates = [{ from = "2021-01-01", percent = "19" }]

[kind.calls-mobile]
label = "Anrufe in Mobilfunknetze"
measure = "seconds"

[plan.fibre]
name = "Glasfaser 1000"
tax = "standard"

[plan.fibre.recurring.base]
label = "Glasfaser 1000"
amount = "49.99"

[plan.fibre.discount.welcome]
label = "Aktionsrabatt"
amount = "-30.00"
scope = "base"
months = 3

[plan.fibre.usage.calls-mobile]
label = "Anrufe in Mobilfunknetze"
price = "0.19"
per = "1 min"
round = "60/60"
"#
    .to_vec(),
)])?;

let subscription = Subscription { window: None, plan: "fibre".into(), start: date!(2026 - 10 - 01), end: None };
let usage = [UsageRecord {
    id: "c1".into(),
    kind: "calls-mobile".into(),
    date: date!(2026 - 11 - 12),
    quantity: 754, // seconds
}];

let rated = rate(&book, &subscription, &PeriodState::new("2026-11".parse()?), &usage)?;
let bill = totals(&book, &rated.charges)?;

let lines: Vec<(String, String)> =
    bill.lines.iter().map(|l| (l.label.clone(), l.amount.to_string())).collect();
assert_eq!(lines, [
    ("Glasfaser 1000".into(), "49.99".into()),
    ("Aktionsrabatt (Monat 2 von 3)".into(), "-30.00".into()),
    ("Anrufe in Mobilfunknetze (13 Min.)".into(), "2.47".into()),
]);
assert_eq!(bill.gross.to_string(), "22.46");
assert_eq!(bill.vat.to_string(), "3.59");

// Every charge says why.
assert!(rated.charges[2].explanation.contains("im 60/60-Takt gerundet auf 13 Min."));
# Ok::<(), telco::Refusal>(())
```

## From files

In an application, read the book directory and pass every `*.toml` with its path
relative to the book root. The order does not matter: the book's content hash is the
same either way.

```rust,no_run
let dir = std::path::Path::new("pricebooks/example-fibre");
let mut files = Vec::new();
for entry in std::fs::read_dir(dir.join("plans"))? {
    let path = entry?.path();
    files.push((format!("plans/{}", path.file_name().unwrap().to_string_lossy()), std::fs::read(&path)?));
}
files.push(("book.toml".to_owned(), std::fs::read(dir.join("book.toml"))?));
let book = telco::compile(&files)?;
println!("{} {}", book.id(), book.hash());
# Ok::<(), Box<dyn std::error::Error>>(())
```

The [CLI](https://hupe1980.github.io/telco/docs/cli/) does exactly this, recursively.
