# telco-core

Pure Rust rating and contract-date library for German telecom billing: compile a TOML price book, rate a subscription's usage and read the explanation on every bill line. The caller supplies all dates and input data; the crate does no I/O.

```sh
cargo add telco-core time --features time/macros   # time for the dates below
```

Rust 1.94 or later. The optional `itemisation` feature keeps each metered voice charge's per-call shares of the rounded line amount in `charge.trace.call_shares` for invoice sealing (in memory only, not serialised); `schema` adds the JSON Schema of the book files. [Rating guide](https://hupe1980.github.io/telco/docs/rating/)

## 🚀 Quick start

```rust
use telco_core::{PeriodState, Subscription, UsageRecord, compile, rate, totals};
use time::macros::date;

// A price book is TOML: plans, prices, the Takt, discounts, VAT rates.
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
recurring.base = { label = "Glasfaser 1000", amount = "49.99" }
discount.welcome = { label = "Aktionsrabatt", amount = "-30.00", scope = "base", months = 3 }
usage.calls-mobile = { label = "Anrufe in Mobilfunknetze", price = "0.19", per = "1 min", round = "60/60" }
"#
    .to_vec(),
)])?;

// Rate November for a contract that started on 1 October, with one 754-second call.
let sub = Subscription { window: None, plan: "fibre".into(), start: date!(2026 - 10 - 01), end: None };
let usage = [UsageRecord { id: "c1".into(), kind: "calls-mobile".into(), date: date!(2026 - 11 - 12), quantity: 754 }];
let rated = rate(&book, &sub, &PeriodState::new("2026-11".parse()?), &usage)?;
let bill = totals(&book, &rated.charges)?;

assert_eq!(bill.lines[2].label, "Anrufe in Mobilfunknetze (13 Min.)");
assert_eq!(bill.lines[2].amount.to_string(), "2.47");
assert_eq!((bill.gross.to_string(), bill.vat.to_string()), ("22.46".into(), "3.59".into()));

// … and every charge says why.
assert_eq!(
    rated.charges[2].explanation,
    "„Anrufe in Mobilfunknetze“: 1 Vorgang, gemessen 12:34 Min., im 60/60-Takt gerundet \
     auf 13 Min.; berechnet 13 Min. zu 0,19 € je Minute. Preisbuch 2026-11."
);
# Ok::<(), telco_core::Refusal>(())
```

## ✨ What it does

- 📒 **A price book you can test.** Plans with recurring charges (billed in advance,
  prorated by calendar day), one-offs, usage with an explicit Takt (`60/60`, `60/1`,
  `1 KB`), allowances, graduated tiers and discounts. Golden tests in the book state
  the lines a case must produce; `telco price check` fails on the first cent.
- 💶 **Exact money.** Decimals, never floats. Charges stay unrounded; each bill line is
  rounded once. Gross books extract VAT from the gross total — 59,97 € stays 59,97 €
  with 9,58 € VAT — and net books add it once per rate.
- 🔎 **Explained.** Every charge carries a trace (rule, price-book version and content
  hash, units raw and rounded, allowance, tier, usage ids) and a German sentence.
  `explain` recomputes a sealed bill and proves each line with cited claims, or names
  what is missing; `grade` checks such briefings against hand-written cases.
- 🔁 **Deterministic and conserving.** Same input, same bytes. Every usage record ends
  in exactly one trace or causes a refusal with a stable code.
- 🇪🇺 **Regulated where it matters.** Dated VAT rates (the 2020 reduction re-rates
  exactly), and books pricing intra-EU calls or SMS above the EU cap are refused.

## 📜 Contract law

`telco_core::contract` computes the dates German law derives from a contract's terms: the
end of the initial term, the last day to cancel, the effective date of a termination
(with the rule that decided it), tacit renewal, the renewal-notice due date, and the
contract block every consumer bill must carry (TK-TransparenzV § 4).

```rust
use telco_core::contract::{Terms, termination};
use time::macros::date;

let terms = Terms { consumer: true, start: date!(2026 - 10 - 01), initial_months: 24, notice_months: 1, renews: true };
let t = termination(&terms, date!(2028 - 09 - 10), None);
assert_eq!((t.effective, t.rule), (date!(2028 - 10 - 10), Some("DE-TKG-56-3-renewed")));
```

## 🧾 The bill as the customer reads it

`telco_core::bill` composes a month — advance charges, corrections of the month before, usage
in arrears — and `telco_core::document` turns a sealed bill into the document the customer
receives: the issuer block § 62 TKG requires, lines grouped per subscription with their
„Warum?", the TK-TransparenzV § 4 contract dates, the payment section (an ISO 11649 RF
reference and an EPC GiroCode, or the SEPA pre-notification with a masked IBAN), the
right to object with its date (§ 62 Abs. 4, § 67 Abs. 2 TKG), and one sentence on what
changed since the last bill. Cancellations are „Stornorechnungen", never „Gutschriften".
The renewal notice of § 56 Abs. 3 TKG comes from the same model. Renderers (HTML, a PDF
that is PDF/UA-1 and PDF/A-3b, XRechnung and ZUGFeRD) only place its strings.

## 🚫 What it is not

Not a database, an HTTP service, a PDF renderer or a CDR collector. It is the pure
core those are built on. Usage arrives already attributed and classified — for CDRs,
see [mediation](https://crates.io/crates/mediation).

## 🛠️ The CLI

`cargo install telco`, then `telco price check <BOOK_DIR>` compiles a book and runs its golden tests. See [the telco crate](https://crates.io/crates/telco).

## 📄 License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0)
or [MIT license](https://opensource.org/licenses/MIT) at your option.
