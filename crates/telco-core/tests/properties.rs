//! Properties over ≥ 1 000 random cases: determinism, chronological batches, usage conservation, money conservation and totality.

mod common;

use proptest::prelude::*;
use telco_core::{Period, PeriodState, Subscription, UsageRecord, rate, totals};
use time::{Date, Month};

fn kinds() -> Vec<&'static str> {
    vec!["data", "sms", "calls-eu", "calls-de", "sms-eu"]
}

fn usage_strategy() -> impl Strategy<Value = Vec<UsageRecord>> {
    prop::collection::vec((0usize..5, 1u8..=30, 0u64..40_000_000_000), 0..60).prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, (k, day, q))| {
                let kind = kinds()[k];
                let quantity = match kind {
                    "sms" | "sms-eu" => q % 5,
                    "data" => q,
                    _ => q % 7_200,
                };
                UsageRecord {
                    id: format!("u{i:03}"),
                    kind: kind.to_owned(),
                    date: Date::from_calendar_date(2026, Month::November, day).unwrap(),
                    quantity,
                }
            })
            .collect()
    })
}

fn sub(plan: &str) -> Subscription {
    Subscription {
        window: None,
        plan: plan.into(),
        start: time::macros::date!(2026 - 01 - 01),
        end: None,
    }
}

fn nov() -> PeriodState {
    PeriodState::new(Period::new(2026, 11).unwrap())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    #[test]
    fn rating_is_deterministic(usage in usage_strategy()) {
        let book = common::book("example-mobile");
        let a = serde_json::to_vec(&rate(&book, &sub("smart-25"), &nov(), &usage).unwrap()).unwrap();
        let mut shuffled = usage.clone();
        shuffled.reverse();
        let b = serde_json::to_vec(&rate(&book, &sub("smart-25"), &nov(), &shuffled).unwrap()).unwrap();
        prop_assert_eq!(a, b);
    }

    #[test]
    fn chronological_batches_equal_one_call(usage in usage_strategy(), split in 0usize..60) {
        let book = common::book("example-mobile");
        let mut sorted = usage.clone();
        sorted.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
        let k = split.min(sorted.len());
        let whole = rate(&book, &sub("smart-25"), &nov(), &sorted).unwrap();
        let first = rate(&book, &sub("smart-25"), &nov(), &sorted[..k]).unwrap();
        let second = rate(&book, &sub("smart-25"), &first.state, &sorted[k..]).unwrap();
        let sum = |cs: &[telco_core::Charge]| cs.iter().map(|c| c.amount).sum::<telco_core::Decimal>();
        let total_split = sum(&first.charges) + sum(&second.charges);
        // Unrounded amounts agree to 28 significant digits (x/60 + y/60 vs (x+y)/60) …
        prop_assert!((sum(&whole.charges) - total_split).abs() < telco_core::Decimal::new(1, 20));
        // … and the bill — lines rounded once — is identical.
        let mut both = first.charges.clone();
        both.extend(second.charges.clone());
        let a = totals(&book, &whole.charges).unwrap();
        let b = totals(&book, &both).unwrap();
        let amounts = |t: &telco_core::Totals| t.lines.iter().map(|l| (l.label.clone(), l.amount)).collect::<Vec<_>>();
        prop_assert_eq!(amounts(&a), amounts(&b));
        prop_assert_eq!(a.gross, b.gross);
        prop_assert_eq!(whole.state.allowance_used, second.state.allowance_used);
        prop_assert_eq!(whole.state.cumulative, second.state.cumulative);
    }

    #[test]
    fn every_usage_id_is_in_exactly_one_trace(usage in usage_strategy()) {
        let book = common::book("example-mobile");
        let rated = rate(&book, &sub("smart-25"), &nov(), &usage).unwrap();
        let mut ids: Vec<&str> = rated.charges.iter().flat_map(|c| c.trace.usage.iter().map(String::as_str)).collect();
        ids.sort_unstable();
        let mut expected: Vec<&str> = usage.iter().map(|u| u.id.as_str()).collect();
        expected.sort_unstable();
        prop_assert_eq!(ids, expected);
    }

    #[test]
    fn tiers_and_lines_conserve_money(usage in usage_strategy()) {
        let book = common::book("example-mobile");
        let data: Vec<UsageRecord> = usage.into_iter().filter(|u| u.kind == "data").collect();
        let rated = rate(&book, &sub("daten-flex"), &nov(), &data).unwrap();
        let t = totals(&book, &rated.charges).unwrap();
        let unrounded: telco_core::Decimal = rated.charges.iter().map(|c| c.amount).sum();
        let lines: telco_core::Decimal = t.lines.iter().map(|l| l.amount).sum();
        let tolerance = telco_core::Decimal::new(5, 3) * telco_core::Decimal::from(t.lines.len().max(1));
        prop_assert!((unrounded - lines).abs() <= tolerance);
        prop_assert_eq!(t.net + t.vat, t.gross);
    }

    #[test]
    fn compile_never_panics_on_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..2_000)) {
        let _ = telco_core::compile(&[("book.toml".to_owned(), bytes)]);
    }

    #[test]
    fn compile_never_panics_on_arbitrary_text(text in "\\PC{0,400}") {
        let _ = telco_core::compile(&[("book.toml".to_owned(), format!("{}\n{text}", common::HEADER).into_bytes())]);
    }

    #[test]
    fn rate_never_panics_on_arbitrary_quantities(q in any::<u64>(), day in 1u8..=30, k in 0usize..5) {
        let book = common::book("example-mobile");
        let usage = [UsageRecord {
            id: "x".into(),
            kind: kinds()[k].into(),
            date: Date::from_calendar_date(2026, Month::November, day).unwrap(),
            quantity: q,
        }];
        let _ = rate(&book, &sub("smart-25"), &nov(), &usage);
    }
}
