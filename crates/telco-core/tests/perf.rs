//! The performance budget: 10 000 usage records for one subscription-month in under a second.

mod common;

use std::time::Instant;

use telco_core::{Period, PeriodState, Subscription, UsageRecord, rate, totals};
use time::{Date, Month};

#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release mode only")]
#[allow(
    clippy::disallowed_methods,
    reason = "the performance test measures wall time"
)]
fn ten_thousand_records_rate_in_under_a_second() {
    let book = common::book("example-mobile");
    let usage: Vec<UsageRecord> = (0..10_000u32)
        .map(|i| UsageRecord {
            id: format!("u{i:05}"),
            kind: ["data", "sms", "calls-eu"][(i % 3) as usize].into(),
            date: Date::from_calendar_date(
                2026,
                Month::November,
                u8::try_from(1 + i % 30).unwrap(),
            )
            .unwrap(),
            quantity: u64::from(i % 3 * 1_000 + 7),
        })
        .collect();
    let sub = Subscription {
        window: None,
        plan: "smart-25".into(),
        start: time::macros::date!(2026 - 01 - 01),
        end: None,
    };
    let started = Instant::now();
    let rated = rate(
        &book,
        &sub,
        &PeriodState::new(Period::new(2026, 11).unwrap()),
        &usage,
    )
    .unwrap();
    let _ = totals(&book, &rated.charges).unwrap();
    let took = started.elapsed();
    assert!(took.as_millis() < 1_000, "took {took:?}");
}
