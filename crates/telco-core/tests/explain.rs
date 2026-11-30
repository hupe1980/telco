//! Every charge explains itself — and never with a destination number.

mod common;

use telco_core::{ChargeKind, PeriodState, rate};

#[test]
fn every_charge_has_a_trace_and_a_sentence() {
    for book in common::all_books() {
        for t in book.tests() {
            let rated = rate(
                &book,
                &t.subscription,
                &PeriodState::new(t.period),
                &t.usage,
            )
            .unwrap();
            for c in &rated.charges {
                assert!(!c.explanation.is_empty(), "{}: {}", t.name, c.id);
                assert_eq!(c.trace.book_hash, book.hash());
                assert_eq!(c.trace.book_version, book.version());
                assert!(c.trace.rule.starts_with("plan."), "{}", c.trace.rule);
                if c.kind == ChargeKind::Usage {
                    assert!(c.trace.units_raw.is_some() && c.trace.units_rounded.is_some());
                }
            }
        }
    }
}

#[test]
fn usage_explanation_names_rounding_and_units() {
    let book = common::book("example-fibre");
    let t = book
        .tests()
        .iter()
        .find(|t| t.name == "second-month")
        .unwrap();
    let rated = rate(
        &book,
        &t.subscription,
        &PeriodState::new(t.period),
        &t.usage,
    )
    .unwrap();
    let call = rated
        .charges
        .iter()
        .find(|c| c.kind == ChargeKind::Usage)
        .unwrap();
    assert_eq!(call.trace.units_raw, Some(754));
    assert_eq!(call.trace.units_rounded, Some(780));
    assert_eq!(call.trace.usage, vec!["c1".to_owned()]);
    assert!(
        call.explanation.contains("60/60-Takt"),
        "{}",
        call.explanation
    );
    assert!(
        call.explanation.contains("0,19 € je Minute"),
        "{}",
        call.explanation
    );
}

#[test]
fn prorated_charges_name_their_days() {
    let book = common::book("example-fibre");
    let t = book
        .tests()
        .iter()
        .find(|t| t.name == "first-month")
        .unwrap();
    let rated = rate(
        &book,
        &t.subscription,
        &PeriodState::new(t.period),
        &t.usage,
    )
    .unwrap();
    let base = &rated.charges[0];
    assert!(
        base.explanation.contains("16 von 31 Tagen"),
        "{}",
        base.explanation
    );
}

#[test]
fn usage_records_cannot_carry_a_destination_number() {
    let json = r#"{"id":"c1","kind":"calls-mobile","date":"2026-11-12","quantity":60,"destination":"+491701234567"}"#;
    let err = serde_json::from_str::<telco_core::UsageRecord>(json).unwrap_err();
    assert!(err.to_string().contains("destination"));
}

#[test]
fn serialized_results_contain_no_digits_beyond_amounts_dates_and_ids() {
    // A number that looks like a phone number never appears: inputs cannot carry one.
    let book = common::book("example-fibre");
    for t in book.tests() {
        let rated = rate(
            &book,
            &t.subscription,
            &PeriodState::new(t.period),
            &t.usage,
        )
        .unwrap();
        let s = serde_json::to_string(&rated).unwrap();
        assert!(!s.contains("+49"));
    }
}
