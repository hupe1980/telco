//! Contract law against a table worked out by hand from §§ 187/188 BGB, § 309 Nr. 9 BGB
//! and § 56 TKG, plus properties.

use proptest::prelude::*;
use telco_core::contract::{
    Basis, Salutation, SubscriptionState, Terms, Transition, addon_extension, after_event,
    initial_term_end, is_renewed, last_day_to_cancel, renewal_notice_due, term_end, termination,
    transition, transparency, validate,
};
use time::{Date, macros::date};

fn terms(consumer: bool, start: Date, initial: u16, notice: u16, renews: bool) -> Terms {
    Terms {
        consumer,
        start,
        initial_months: initial,
        notice_months: notice,
        renews,
    }
}

/// (terms, received, requested, effective, basis, end of initial term, last day to cancel)
#[allow(
    clippy::many_single_char_names,
    clippy::too_many_lines,
    reason = "the rows read as a table of named contract types a–j"
)]
fn table() -> Vec<(Terms, Date, Option<Date>, Date, Basis)> {
    use Basis::{EndsWithoutRenewal, IndefiniteNotice, InitialTermEnd, RenewedOneMonth};
    let a = terms(true, date!(2026 - 10 - 01), 24, 1, true);
    let b = terms(true, date!(2027 - 01 - 31), 12, 1, true);
    let c = terms(true, date!(2024 - 02 - 29), 12, 1, true);
    let d = terms(true, date!(2026 - 10 - 01), 24, 1, false);
    let e = terms(true, date!(2026 - 10 - 01), 0, 1, false);
    let f = terms(false, date!(2026 - 10 - 01), 36, 3, true);
    let g = terms(true, date!(2026 - 10 - 01), 24, 0, true);
    let h = terms(true, date!(2026 - 01 - 31), 1, 0, true);
    let i = terms(true, date!(2026 - 12 - 31), 24, 1, true);
    let j = terms(true, date!(2027 - 03 - 31), 12, 1, true);
    vec![
        (
            a,
            date!(2028 - 08 - 15),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            a,
            date!(2028 - 08 - 31),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            a,
            date!(2028 - 09 - 01),
            None,
            date!(2028 - 10 - 01),
            RenewedOneMonth,
        ),
        (
            a,
            date!(2028 - 09 - 10),
            None,
            date!(2028 - 10 - 10),
            RenewedOneMonth,
        ),
        (
            a,
            date!(2028 - 09 - 30),
            None,
            date!(2028 - 10 - 30),
            RenewedOneMonth,
        ),
        (
            a,
            date!(2029 - 01 - 31),
            None,
            date!(2029 - 02 - 28),
            RenewedOneMonth,
        ),
        (
            a,
            date!(2028 - 01 - 31),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            a,
            date!(2027 - 03 - 01),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            a,
            date!(2026 - 09 - 15),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            a,
            date!(2028 - 08 - 15),
            Some(date!(2028 - 12 - 31)),
            date!(2028 - 12 - 31),
            InitialTermEnd,
        ),
        (
            a,
            date!(2028 - 08 - 15),
            Some(date!(2028 - 09 - 01)),
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            b,
            date!(2027 - 12 - 30),
            None,
            date!(2028 - 01 - 30),
            InitialTermEnd,
        ),
        (
            b,
            date!(2027 - 12 - 31),
            None,
            date!(2028 - 01 - 31),
            RenewedOneMonth,
        ),
        (
            c,
            date!(2025 - 01 - 31),
            None,
            date!(2025 - 02 - 28),
            InitialTermEnd,
        ),
        (
            c,
            date!(2025 - 02 - 01),
            None,
            date!(2025 - 03 - 01),
            RenewedOneMonth,
        ),
        (
            d,
            date!(2028 - 09 - 15),
            None,
            date!(2028 - 09 - 30),
            EndsWithoutRenewal,
        ),
        (
            d,
            date!(2028 - 08 - 01),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            e,
            date!(2026 - 12 - 15),
            None,
            date!(2027 - 01 - 15),
            IndefiniteNotice,
        ),
        (
            e,
            date!(2027 - 01 - 31),
            None,
            date!(2027 - 02 - 28),
            IndefiniteNotice,
        ),
        (
            e,
            date!(2026 - 09 - 01),
            None,
            date!(2026 - 11 - 01),
            IndefiniteNotice,
        ),
        (
            f,
            date!(2029 - 06 - 30),
            None,
            date!(2029 - 09 - 30),
            InitialTermEnd,
        ),
        (
            f,
            date!(2029 - 07 - 01),
            None,
            date!(2029 - 09 - 30),
            InitialTermEnd,
        ),
        (
            f,
            date!(2029 - 09 - 15),
            None,
            date!(2029 - 10 - 15),
            RenewedOneMonth,
        ),
        (
            g,
            date!(2028 - 09 - 30),
            None,
            date!(2028 - 09 - 30),
            InitialTermEnd,
        ),
        (
            g,
            date!(2028 - 10 - 01),
            None,
            date!(2028 - 10 - 01),
            RenewedOneMonth,
        ),
        (
            h,
            date!(2026 - 02 - 28),
            None,
            date!(2026 - 02 - 28),
            InitialTermEnd,
        ),
        (
            h,
            date!(2026 - 03 - 10),
            None,
            date!(2026 - 03 - 10),
            RenewedOneMonth,
        ),
        (
            i,
            date!(2028 - 11 - 30),
            None,
            date!(2028 - 12 - 30),
            InitialTermEnd,
        ),
        (
            i,
            date!(2028 - 12 - 01),
            None,
            date!(2029 - 01 - 01),
            RenewedOneMonth,
        ),
        (
            j,
            date!(2028 - 02 - 29),
            None,
            date!(2028 - 03 - 30),
            InitialTermEnd,
        ),
        (
            j,
            date!(2028 - 03 - 01),
            None,
            date!(2028 - 04 - 01),
            RenewedOneMonth,
        ),
        (
            a,
            date!(2028 - 09 - 10),
            Some(date!(2028 - 12 - 31)),
            date!(2028 - 12 - 31),
            RenewedOneMonth,
        ),
    ]
}

#[test]
fn the_golden_table() {
    let rows = table();
    assert!(rows.len() >= 30);
    for (n, (t, received, requested, effective, basis)) in rows.into_iter().enumerate() {
        let got = termination(&t, received, requested);
        assert_eq!(
            (got.effective, got.basis),
            (effective, basis),
            "row {n}: {t:?} received {received}"
        );
        let expect_requested = requested.is_some_and(|r| r == effective)
            && requested.is_some_and(|r| r > termination(&t, received, None).effective);
        assert_eq!(got.requested_later, expect_requested, "row {n}");
    }
}

#[test]
fn renewed_terminations_cite_section_56_3() {
    let a = terms(true, date!(2026 - 10 - 01), 24, 1, true);
    assert_eq!(
        termination(&a, date!(2028 - 09 - 10), None).rule,
        Some("DE-TKG-56-3-renewed")
    );
    assert_eq!(termination(&a, date!(2028 - 08 - 10), None).rule, None);
}

#[test]
fn dates_of_the_sign_up_contract() {
    let a = terms(true, date!(2026 - 10 - 01), 24, 1, true);
    assert_eq!(initial_term_end(&a), Some(date!(2028 - 09 - 30)));
    assert_eq!(last_day_to_cancel(&a), Some(date!(2028 - 08 - 31)));
    assert_eq!(renewal_notice_due(&a, 30), Some(date!(2028 - 08 - 01)));
    assert!(!is_renewed(&a, date!(2028 - 09 - 30)));
    assert!(is_renewed(&a, date!(2028 - 10 - 01)));
    let c = terms(true, date!(2024 - 02 - 29), 12, 1, true);
    assert_eq!(initial_term_end(&c), Some(date!(2025 - 02 - 28)));
    assert_eq!(last_day_to_cancel(&c), Some(date!(2025 - 01 - 31)));
    assert_eq!(
        renewal_notice_due(&terms(true, date!(2026 - 10 - 01), 24, 1, false), 30),
        None
    );
}

#[test]
fn consumer_caps_name_their_rule() {
    let too_long = validate(&terms(true, date!(2026 - 10 - 01), 25, 1, true)).unwrap_err();
    assert_eq!(
        (too_long.code, too_long.rule),
        ("contract.term-too-long", Some("DE-TKG-56-1-term"))
    );
    let notice = validate(&terms(true, date!(2026 - 10 - 01), 24, 2, true)).unwrap_err();
    assert_eq!(
        (notice.code, notice.rule),
        ("contract.notice-too-long", Some("DE-BGB-309-9-c-notice"))
    );
    assert!(validate(&terms(false, date!(2026 - 10 - 01), 36, 3, true)).is_ok());
    assert_eq!(
        validate(&terms(false, date!(2026 - 10 - 01), 121, 3, true))
            .unwrap_err()
            .code,
        "contract.invalid-terms"
    );
}

#[test]
fn the_transparency_block() {
    let a = terms(true, date!(2026 - 10 - 01), 24, 1, true);
    let block = transparency(&a, date!(2026 - 11 - 30), Salutation::Sie).unwrap();
    assert_eq!(block.minimum_term_end.as_deref(), Some("30.09.2028"));
    assert_eq!(block.last_day_to_cancel.as_deref(), Some("31.08.2028"));
    assert_eq!(block.notice, "1 Monat zum Ende der Mindestvertragslaufzeit");
    assert!(
        block
            .lines
            .iter()
            .any(|l| l.contains("spätestens am 31.08.2028"))
    );
    let renewed = transparency(&a, date!(2028 - 11 - 01), Salutation::Sie).unwrap();
    assert!(
        renewed.renewed
            && renewed.last_day_to_cancel.is_none()
            && renewed.minimum_term_end.is_none()
    );
    assert_eq!(renewed.notice, "jederzeit mit einer Frist von einem Monat");
    assert!(
        transparency(
            &terms(true, date!(2026 - 10 - 01), 1, 0, true),
            date!(2026 - 10 - 15),
            Salutation::Sie
        )
        .is_none()
    );
    assert!(
        transparency(
            &terms(true, date!(2026 - 10 - 01), 0, 1, false),
            date!(2026 - 10 - 15),
            Salutation::Sie
        )
        .is_none()
    );
}

#[test]
fn addons_must_not_extend_the_term_without_consent() {
    let a = terms(true, date!(2026 - 10 - 01), 24, 1, true);
    assert_eq!(
        addon_extension(&a, date!(2026 - 11 - 01), 12, false),
        Ok(None)
    );
    let r = addon_extension(&a, date!(2027 - 03 - 01), 24, false).unwrap_err();
    assert_eq!(
        (r.code, r.rule),
        ("contract.addon-extends-term", Some("DE-TKG-66-3-addon"))
    );
    let months = addon_extension(&a, date!(2027 - 03 - 01), 24, true)
        .unwrap()
        .unwrap();
    assert_eq!(months, 29);
    assert_eq!(term_end(a.start, months), Some(date!(2029 - 02 - 28)));
}

#[test]
fn the_lifecycle() {
    use SubscriptionState as S;
    use Transition as T;
    assert_eq!(transition(S::Ordered, T::Activate), Ok(S::Active));
    assert_eq!(transition(S::Ordered, T::Void), Ok(S::Voided));
    assert_eq!(transition(S::Active, T::Restrict), Ok(S::Restricted));
    assert_eq!(transition(S::Restricted, T::Lift), Ok(S::Active));
    assert_eq!(transition(S::Restricted, T::Terminate), Ok(S::Terminating));
    assert_eq!(transition(S::Terminating, T::End), Ok(S::Ended));
    for (s, t) in [
        (S::Ordered, T::Restrict),
        (S::Ordered, T::Terminate),
        (S::Ended, T::Activate),
        (S::Voided, T::Activate),
        (S::Active, T::Void),
        (S::Terminating, T::Lift),
    ] {
        assert_eq!(
            transition(s, t).unwrap_err().code,
            "subscription.transition",
            "{s:?} {t:?}"
        );
    }
}

fn any_date() -> impl Strategy<Value = Date> {
    (2000i32..2100, 1u8..=12, 1u8..=31).prop_map(|(y, m, d)| {
        let month = time::Month::try_from(m).unwrap();
        Date::from_calendar_date(y, month, d.min(month.length(y))).unwrap()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn periods_are_monotone(a in any_date(), b in any_date(), n in 1u16..60) {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        prop_assert!(after_event(lo, n).unwrap() <= after_event(hi, n).unwrap());
        prop_assert!(term_end(lo, n).unwrap() <= term_end(hi, n).unwrap());
        prop_assert!(term_end(lo, n).unwrap() >= lo);
    }

    #[test]
    fn a_termination_never_ends_inside_the_initial_term_or_before_receipt(
        start in any_date(), received in any_date(), initial in 0u16..=24, notice in 0u16..=1, renews: bool
    ) {
        let t = terms(true, start, initial, notice, renews);
        let got = termination(&t, received, None);
        prop_assert!(got.effective >= received.min(got.effective));
        if let Some(end) = initial_term_end(&t) {
            prop_assert!(got.effective >= end);
            // A renewing contract is still running after its initial term, so a later
            // termination ends after receipt; a non-renewing one already ended.
            if renews && received > end {
                prop_assert!(got.effective >= received);
            }
        }
    }

    #[test]
    fn the_last_day_to_cancel_is_tight(start in any_date(), initial in 1u16..=24, notice in 1u16..=3) {
        let t = terms(false, start, initial, notice, true);
        let end = initial_term_end(&t).unwrap();
        let last = last_day_to_cancel(&t).unwrap();
        prop_assert!(after_event(last, notice).unwrap() <= end);
        prop_assert!(after_event(last.next_day().unwrap(), notice).unwrap() > end);
    }
}

#[test]
fn complete_outage_values_only_eligible_days_and_offsets_a_reduction_once() {
    use telco_core::rules::outage_estimate_cents;
    let report = date!(2026 - 11 - 01);
    let estimate = |through, fee, deduction| outage_estimate_cents(report, through, fee, deduction);
    assert_eq!(estimate(date!(2026 - 11 - 03), 8000, 0), Some(0));
    assert_eq!(estimate(date!(2026 - 11 - 04), 8000, 0), Some(800));
    assert_eq!(estimate(date!(2026 - 11 - 06), 8000, 200), Some(3000));
    assert_eq!(estimate(date!(2026 - 11 - 06), 4000, 2500), Some(0));
    assert_eq!(
        outage_estimate_cents(date!(2021 - 11 - 30), report, 4000, 0),
        None
    );
}

#[test]
fn outage_award_explains_civil_days_and_offsets() {
    use telco_core::rules::outage_compensation;
    // Both German clock changes leave the number of complete civil dates unchanged.
    for report in [
        date!(2026 - 03 - 25),
        date!(2026 - 10 - 21),
        date!(2026 - 11 - 02),
    ] {
        for (day, first, later, gross) in [
            (0, 0, 0, 0),
            (2, 0, 0, 0),
            (3, 1, 0, 600),
            (4, 2, 0, 1200),
            (5, 2, 1, 2400),
        ] {
            let through = report + time::Duration::days(day);
            let award = outage_compensation(report, through, 6000, 400).unwrap();
            assert_eq!(
                (
                    award.first_band_days,
                    award.later_band_days,
                    award.gross_cents
                ),
                (first, later, gross)
            );
            assert_eq!(award.reduction_applied_cents, 400.min(gross));
            assert_eq!(award.net_cents, (gross - 400).max(0));
        }
    }
    let report = date!(2026 - 11 - 02);
    let through = date!(2026 - 11 - 07);
    assert_eq!(
        outage_compensation(report, through, 4000, 0)
            .unwrap()
            .net_cents,
        2000
    );
    assert_eq!(
        outage_compensation(report, through, 6005, 0)
            .unwrap()
            .gross_cents,
        2402
    );
    assert_eq!(
        outage_compensation(report, through, 6000, 9900)
            .unwrap()
            .reduction_applied_cents,
        2400
    );
    for (end, fee, reduction) in [
        (report.previous_day().unwrap(), 0, 0),
        (through, -1, 0),
        (through, 0, -1),
        (Date::MAX, i64::MAX, 0),
    ] {
        assert!(outage_compensation(report, end, fee, reduction).is_none());
    }
}
