//! Bill composition: advance, corrections, usage, the final month — against amounts
//! worked out by hand from the fibre book.

mod common;

use telco_core::bill::{
    BillCharge, BillInput, Composed, LineKind, PlanSlice, SubscriptionInput, UsageInput, compose,
};
use telco_core::{Decimal, PriceBook, UsageRecord};
use time::{Date, macros::date};

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn fibre() -> PriceBook {
    common::book("example-fibre")
}

fn slice(plan: &str, from: Date, to: Option<Date>) -> PlanSlice {
    PlanSlice {
        plan: plan.into(),
        book_version: "2026-11".into(),
        from,
        to,
    }
}

fn sub(active_from: Date, ends_on: Option<Date>, slices: Vec<PlanSlice>) -> SubscriptionInput {
    SubscriptionInput {
        id: "s1".into(),
        active_from: Some(active_from),
        ends_on,
        slices,
    }
}

fn compose_with(
    book: &PriceBook,
    period: &str,
    s: &SubscriptionInput,
    usage: &[UsageInput],
    billed: &[BillCharge],
) -> Composed {
    let books = |v: &str| (v == book.version()).then_some(book);
    compose(
        &books,
        &BillInput {
            period: period.parse().unwrap(),
            subscriptions: std::slice::from_ref(s),
            usage,
            billed_previous: billed,
        },
    )
    .unwrap()
}

fn lines(c: &Composed) -> Vec<(String, Decimal)> {
    c.totals
        .lines
        .iter()
        .map(|l| (l.label.clone(), l.amount))
        .collect()
}

/// Every line resolves to charges of the bill, and every one of them says why.
fn assert_explained(c: &Composed) {
    for line in &c.totals.lines {
        assert!(!line.charges.is_empty(), "{} has no charges", line.label);
        for id in &line.charges {
            let charge = c
                .charges
                .iter()
                .find(|b| &b.charge.id == id)
                .unwrap_or_else(|| panic!("{} cites unknown charge {id}", line.label));
            assert!(
                !charge.charge.explanation.trim().is_empty(),
                "{id} has no explanation"
            );
        }
    }
}

fn call(id: &str, day: Date, seconds: u64) -> UsageInput {
    UsageInput {
        subscription: "s1".into(),
        record: UsageRecord {
            id: id.into(),
            kind: "calls-mobile".into(),
            date: day,
            quantity: seconds,
        },
    }
}

#[test]
fn october_is_billed_from_activation_in_advance() {
    let book = fibre();
    let s = sub(
        date!(2026 - 10 - 05),
        None,
        vec![slice("glasfaser-1000", date!(2026 - 10 - 01), None)],
    );
    let oct = compose_with(&book, "2026-10", &s, &[], &[]);
    assert_eq!(
        lines(&oct),
        [
            ("Glasfaser 1000".into(), d("43.54")),
            ("Telefon-Flat Festnetz".into(), d("4.35")),
            ("Router".into(), d("4.35")),
            ("Bereitstellung".into(), d("69.99")),
            ("Aktionsrabatt (Monat 1 von 3)".into(), d("-26.13")),
        ]
    );
    assert_eq!(oct.totals.gross, d("96.10"));
}

#[test]
fn november_adds_octobers_calls_and_no_correction() {
    let book = fibre();
    let s = sub(
        date!(2026 - 10 - 05),
        None,
        vec![slice("glasfaser-1000", date!(2026 - 10 - 01), None)],
    );
    let oct = compose_with(&book, "2026-10", &s, &[], &[]);
    let nov = compose_with(
        &book,
        "2026-11",
        &s,
        &[call("c1", date!(2026 - 10 - 12), 754)],
        &oct.charges,
    );
    assert_eq!(
        lines(&nov),
        [
            ("Glasfaser 1000".into(), d("49.99")),
            ("Telefon-Flat Festnetz".into(), d("4.99")),
            ("Router".into(), d("4.99")),
            ("Aktionsrabatt (Monat 2 von 3)".into(), d("-30.00")),
            ("Anrufe in Mobilfunknetze (13 Min.)".into(), d("2.47")),
        ]
    );
    assert!(nov.charges.iter().all(|c| c.kind != LineKind::Correction));
}

#[test]
fn a_plan_change_corrects_itself_next_month() {
    let book = fibre();
    let before = sub(
        date!(2026 - 10 - 01),
        None,
        vec![slice("glasfaser-1000", date!(2026 - 10 - 01), None)],
    );
    let nov = compose_with(&book, "2026-11", &before, &[], &[]);
    let after = sub(
        date!(2026 - 10 - 01),
        None,
        vec![
            slice(
                "glasfaser-1000",
                date!(2026 - 10 - 01),
                Some(date!(2026 - 11 - 16)),
            ),
            slice("glasfaser-2000", date!(2026 - 11 - 16), None),
        ],
    );
    let dec = compose_with(&book, "2026-12", &after, &[], &nov.charges);
    let corrections: Vec<(String, Decimal)> = dec
        .totals
        .lines
        .iter()
        .filter(|l| l.label.starts_with("Korrektur"))
        .map(|l| (l.label.clone(), l.amount))
        .collect();
    assert_eq!(
        corrections,
        [
            // The base fee: 15 days old plan + 15 days new plan − a month old plan, one line.
            ("Korrektur November 2026: Glasfaser 2000".into(), d("5.00")),
            // Phone flat and router cost the same on both plans: no line.
            // The discount scoped to the old plan's base no longer applies to its second half.
            (
                "Korrektur November 2026: Aktionsrabatt (Monat 2 von 3)".into(),
                d("15.00")
            ),
        ]
    );
    let advance: Vec<&str> = dec
        .totals
        .lines
        .iter()
        .filter(|l| !l.label.starts_with("Korrektur"))
        .map(|l| l.label.as_str())
        .collect();
    assert_eq!(
        advance,
        ["Glasfaser 2000", "Telefon-Flat Festnetz", "Router"]
    );
    let c = dec
        .charges
        .iter()
        .find(|c| c.kind == LineKind::Correction && c.key == "recurring/base/19")
        .unwrap();
    assert!(
        c.charge
            .explanation
            .contains("Berechnet waren 49,99 €; neu berechnet 54,99 €"),
        "{}",
        c.charge.explanation
    );
    assert_explained(&nov);
    assert_explained(&dec);
}

#[test]
fn the_final_month_credits_unused_days() {
    let book = fibre();
    let running = sub(
        date!(2026 - 01 - 01),
        None,
        vec![slice("glasfaser-1000", date!(2026 - 01 - 01), None)],
    );
    let sep = compose_with(&book, "2028-09", &running, &[], &[]);
    let ended = sub(
        date!(2026 - 01 - 01),
        Some(date!(2028 - 09 - 15)),
        running.slices.clone(),
    );
    let oct = compose_with(&book, "2028-10", &ended, &[], &sep.charges);
    assert_eq!(
        lines(&oct),
        [
            (
                "Korrektur September 2028: Glasfaser 1000".into(),
                d("-25.00")
            ),
            (
                "Korrektur September 2028: Telefon-Flat Festnetz".into(),
                d("-2.50")
            ),
            ("Korrektur September 2028: Router".into(), d("-2.50")),
        ]
    );
    assert_explained(&oct);
}

#[test]
fn composition_is_deterministic_and_refuses_unknown_and_mixed_books() {
    let book = fibre();
    let s = sub(
        date!(2026 - 10 - 05),
        None,
        vec![slice("glasfaser-1000", date!(2026 - 10 - 01), None)],
    );
    let a = serde_json::to_vec(&compose_with(
        &book,
        "2026-11",
        &s,
        &[call("c1", date!(2026 - 10 - 12), 754)],
        &[],
    ))
    .unwrap();
    let b = serde_json::to_vec(&compose_with(
        &book,
        "2026-11",
        &s,
        &[call("c1", date!(2026 - 10 - 12), 754)],
        &[],
    ))
    .unwrap();
    assert_eq!(a, b);

    let none = |_: &str| None;
    let r = compose(
        &none,
        &BillInput {
            period: "2026-11".parse().unwrap(),
            subscriptions: std::slice::from_ref(&s),
            usage: &[],
            billed_previous: &[],
        },
    )
    .unwrap_err();
    assert_eq!(r.code, "bill.unknown-book");

    let business = common::book("example-business");
    let books = |v: &str| match v {
        "2026-11" => Some(&book),
        "net" => Some(&business),
        _ => None,
    };
    let two = vec![
        s.clone(),
        SubscriptionInput {
            id: "s2".into(),
            active_from: Some(date!(2026 - 10 - 01)),
            ends_on: None,
            slices: vec![PlanSlice {
                plan: "business-fibre".into(),
                book_version: "net".into(),
                from: date!(2026 - 10 - 01),
                to: None,
            }],
        },
    ];
    let r = compose(
        &books,
        &BillInput {
            period: "2026-11".parse().unwrap(),
            subscriptions: &two,
            usage: &[],
            billed_previous: &[],
        },
    )
    .unwrap_err();
    assert_eq!(r.code, "bill.mixed-prices");
}

#[test]
fn usage_on_an_inactive_day_is_refused_not_dropped() {
    let book = fibre();
    let s = sub(
        date!(2026 - 10 - 15),
        None,
        vec![slice("glasfaser-1000", date!(2026 - 10 - 01), None)],
    );
    let books = |v: &str| (v == book.version()).then_some(&book);
    let r = compose(
        &books,
        &BillInput {
            period: "2026-11".parse().unwrap(),
            subscriptions: std::slice::from_ref(&s),
            usage: &[call("early", date!(2026 - 10 - 03), 60)],
            billed_previous: &[],
        },
    )
    .unwrap_err();
    assert_eq!(
        (r.code, r.at.as_deref()),
        ("rate.outside-period", Some("early"))
    );
}
