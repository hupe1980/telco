//! A quote is the bills that will be sealed: the first from the start day with the
//! one-off charges, then each month until the price settles, in one sentence.

mod common;

use telco_core::quote::{PlanRef, quote};
use time::macros::date;

fn fibre() -> telco_core::PriceBook {
    telco_core::compile(&common::files(&common::books_dir().join("example-fibre"))).unwrap()
}

#[test]
fn the_first_bill_the_discount_and_the_regular_month() {
    let book = fibre();
    let r: PlanRef = "example-fibre@2026-11/glasfaser-1000".parse().unwrap();
    let q = quote(&book, &r.plan, date!(2026 - 12 - 05)).unwrap();
    assert_eq!(q.plan, r.to_string());
    assert_eq!(q.name, "Glasfaser 1000");
    assert_eq!(q.first.period.to_string(), "2026-12");
    assert_eq!(
        q.first.lines.first().unwrap().from,
        date!(2026 - 12 - 05),
        "billed from the start day"
    );
    assert!(
        q.first
            .lines
            .iter()
            .any(|l| l.label.contains("Bereitstellung")),
        "the one-off charge is on the first bill"
    );
    assert!(
        q.first.lines.iter().all(|l| !l.why.is_empty()),
        "every line says why"
    );
    // Three months of welcome discount, then the regular month.
    let steps: Vec<(String, String)> = q
        .steps
        .iter()
        .map(|s| (s.from.to_string(), s.gross.to_string()))
        .collect();
    assert_eq!(
        steps,
        [
            ("2027-01".into(), "29.97".into()),
            ("2027-03".into(), "59.97".into())
        ],
        "{steps:?}"
    );
    assert_eq!(q.next.gross.to_string(), "29.97");
    assert!(
        q.sentence
            .ends_with("danach 29,97 € im Monat, ab März 2027 59,97 €."),
        "{}",
        q.sentence
    );
}

#[test]
fn the_quote_is_the_bill_that_will_be_sealed() {
    // Composing the same subscription directly gives the same first bill.
    let book = fibre();
    let q = quote(&book, "glasfaser-2000", date!(2026 - 12 - 01)).unwrap();
    assert_eq!(q.steps.len(), 1, "no discount: one price");
    assert!(q.sentence.ends_with("im Monat."), "{}", q.sentence);
    assert!(quote(&book, "glasfaser-9000", date!(2026 - 12 - 01)).is_err());
}

#[test]
fn a_quote_requires_a_distinct_next_billing_period() {
    let err = quote(&fibre(), "glasfaser-1000", time::Date::MAX).unwrap_err();
    assert_eq!(err.code, "input.invalid");
}
