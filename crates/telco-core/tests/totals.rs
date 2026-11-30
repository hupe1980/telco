//! Lines are rounded once and VAT is extracted (gross) or added (net).

mod common;

use telco_core::{Decimal, PeriodState, Subscription, UsageRecord, rate, totals};
use time::macros::date;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

#[test]
fn gross_extraction_59_97() {
    let book = common::book("example-fibre");
    let t = book
        .tests()
        .iter()
        .find(|t| t.name == "fourth-month")
        .unwrap();
    let rated = rate(&book, &t.subscription, &PeriodState::new(t.period), &[]).unwrap();
    let tot = totals(&book, &rated.charges).unwrap();
    assert_eq!(
        (tot.gross, tot.vat, tot.net),
        (d("59.97"), d("9.58"), d("50.39"))
    );
    assert_eq!(tot.net + tot.vat, tot.gross);
}

#[test]
fn net_book_adds_vat_on_the_net_total() {
    let book = common::book("example-business");
    let t = book
        .tests()
        .iter()
        .find(|test| test.name == "full-month")
        .unwrap();
    let rated = rate(&book, &t.subscription, &PeriodState::new(t.period), &[]).unwrap();
    let tot = totals(&book, &rated.charges).unwrap();
    assert_eq!(
        (tot.net, tot.vat, tot.gross),
        (d("104.00"), d("19.76"), d("123.76"))
    );
}

#[test]
fn many_short_calls_are_rounded_once_not_per_call() {
    let book = common::inline(&format!(
        "{}\n[kind.calls]\nlabel = \"Anrufe\"\nmeasure = \"seconds\"\n[plan.p]\nname = \"P\"\ntax = \"standard\"\nusage.calls = {{ label = \"Anrufe\", price = \"0.19\", per = \"1 min\", round = \"1/1\" }}\n",
        common::HEADER
    ))
    .unwrap();
    let usage: Vec<UsageRecord> = (0..1000)
        .map(|i| UsageRecord {
            id: format!("c{i:04}"),
            kind: "calls".into(),
            date: date!(2026 - 11 - 02),
            quantity: 1,
        })
        .collect();
    let sub = Subscription {
        window: None,
        plan: "p".into(),
        start: date!(2026 - 01 - 01),
        end: None,
    };
    let rated = rate(
        &book,
        &sub,
        &PeriodState::new("2026-11".parse().unwrap()),
        &usage,
    )
    .unwrap();
    let tot = totals(&book, &rated.charges).unwrap();
    assert_eq!(tot.lines.len(), 1);
    assert_eq!(tot.lines[0].amount, d("3.17"));
}

#[test]
fn a_vat_change_inside_a_month_splits_the_recurring_charge() {
    let book = common::inline(
        r#"
[book]
id = "t"
version = "1"
prices = "gross"
currency = "EUR"
[tax.standard]
rates = [{ from = "2019-01-01", percent = "19" }, { from = "2026-11-16", percent = "7" }]
[plan.p]
name = "P"
tax = "standard"
recurring.base = { label = "Basis", amount = "30.00" }
"#,
    )
    .unwrap();
    let sub = Subscription {
        window: None,
        plan: "p".into(),
        start: date!(2026 - 01 - 01),
        end: None,
    };
    let rated = rate(
        &book,
        &sub,
        &PeriodState::new("2026-11".parse().unwrap()),
        &[],
    )
    .unwrap();
    assert_eq!(rated.charges.len(), 2);
    assert_eq!(rated.charges[0].amount, d("15"));
    assert_eq!(rated.charges[0].rate, d("19"));
    assert_eq!(rated.charges[1].rate, d("7"));
    let tot = totals(&book, &rated.charges).unwrap();
    assert_eq!(tot.by_rate.len(), 2);
    assert_eq!(tot.gross, d("30.00"));
    assert_eq!(tot.net + tot.vat, tot.gross);
}

#[test]
fn a_discount_larger_than_its_charge_is_capped_at_the_charge() {
    let book = common::inline(&format!(
        "{}\n[plan.p]\nname = \"P\"\ntax = \"standard\"\nrecurring.base = {{ label = \"Basis\", amount = \"9.99\" }}\ndiscount.big = {{ label = \"Rabatt\", amount = \"-30.00\", scope = \"base\", months = 3 }}\n",
        common::HEADER
    ))
    .unwrap();
    let sub = Subscription {
        window: None,
        plan: "p".into(),
        start: date!(2026 - 11 - 01),
        end: None,
    };
    let rated = rate(
        &book,
        &sub,
        &PeriodState::new("2026-11".parse().unwrap()),
        &[],
    )
    .unwrap();
    let tot = totals(&book, &rated.charges).unwrap();
    assert_eq!(tot.lines[1].amount, d("-9.99"));
    assert_eq!(tot.gross, d("0.00"));
}

#[test]
fn charges_from_another_book_are_refused() {
    let a = common::book("example-fibre");
    let b = common::book("example-business");
    let t = &b.tests()[0];
    let rated = rate(&b, &t.subscription, &PeriodState::new(t.period), &[]).unwrap();
    assert_eq!(
        totals(&a, &rated.charges).unwrap_err().code,
        "totals.mixed-books"
    );
}

#[cfg(feature = "itemisation")]
#[test]
fn itemised_call_shares_conserve_each_line_across_allowances_tiers_and_fractional_cents() {
    let book = common::inline(&format!(
        r#"{}
[kind.voice]
label = "Telefon"
measure = "seconds"
[plan.p]
name = "Telefon"
tax = "standard"
[plan.p.allowance.free]
label = "Inklusive"
kinds = ["voice"]
units = "1 s"
[plan.p.usage.voice]
label = "Telefonie"
per = "1 s"
round = "none"
[[plan.p.usage.voice.tiers]]
up_to = "3 s"
price = "0.005"
[[plan.p.usage.voice.tiers]]
price = "0.015"
"#,
        common::HEADER
    ))
    .unwrap();
    let date = date!(2026 - 11 - 01);
    let sub = Subscription {
        window: None,
        plan: "p".into(),
        start: date,
        end: None,
    };
    let records = [("c", 2), ("b", 2), ("a", 1), ("0", 1)].map(|(id, quantity)| UsageRecord {
        id: id.into(),
        kind: "voice".into(),
        date,
        quantity,
    });
    let rated = rate(
        &book,
        &sub,
        &PeriodState::new(telco_core::Period::containing(date)),
        &records,
    )
    .unwrap();
    let lines = totals(&book, &rated.charges).unwrap().lines;
    for (charge, line) in rated.charges.iter().zip(&lines) {
        let total: Decimal = charge
            .trace
            .call_shares
            .entries
            .iter()
            .map(|s| s.amount)
            .sum();
        assert_eq!(total, line.amount);
    }
    let shares: Vec<_> = rated
        .charges
        .iter()
        .flat_map(|c| {
            c.trace
                .call_shares
                .entries
                .iter()
                .map(|s| (s.id.as_str(), s.units, s.amount))
        })
        .collect();
    assert_eq!(
        shares,
        [
            ("0", 0, d("0.00")),
            ("a", 1, d("0.01")),
            ("b", 2, d("0.01")),
            ("c", 2, d("0.03"))
        ]
    );
}
