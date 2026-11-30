//! Every refusal code has a case that produces it.

mod common;

use common::{HEADER, inline};
use telco_core::refusal::codes;
use telco_core::{Period, PeriodState, Subscription, UsageRecord, compile, rate, totals};
use time::macros::date;

fn plan(body: &str) -> String {
    format!(
        "{HEADER}\n[kind.calls]\nlabel = \"Anrufe\"\nmeasure = \"seconds\"\n[kind.sms]\nlabel = \"SMS\"\nmeasure = \"count\"\n[plan.p]\nname = \"P\"\ntax = \"standard\"\n{body}\n"
    )
}

fn book_code(toml: &str) -> &'static str {
    inline(toml).unwrap_err().code
}

#[test]
fn book_parse() {
    assert_eq!(book_code("[book\n"), codes::BOOK_PARSE);
    let r = compile(&[("book.toml".into(), vec![0xff, 0xfe])]).unwrap_err();
    assert_eq!(r.code, codes::BOOK_PARSE);
}

#[test]
fn book_unknown_key_suggests_the_nearest() {
    let r = inline(&plan(
        "[plan.p.recuring.base]\nlabel = \"a\"\namount = \"1\"",
    ))
    .unwrap_err();
    assert_eq!(r.code, codes::BOOK_UNKNOWN_KEY);
    assert_eq!(r.fix.as_deref(), Some("did you mean „recurring“?"));
    assert!(r.at.unwrap().starts_with("book.toml:"));
}

#[test]
fn book_missing() {
    assert_eq!(
        compile(&[("plans/a.toml".into(), b"".to_vec())])
            .unwrap_err()
            .code,
        codes::BOOK_MISSING
    );
    assert_eq!(book_code("[book]\nid = \"x\"\n"), codes::BOOK_MISSING);
}

#[test]
fn book_invalid_value() {
    assert_eq!(
        book_code(&plan("recurring.b = { label = \"a\", amount = \"49,99\" }")),
        codes::BOOK_INVALID_VALUE
    );
    assert_eq!(
        book_code(&plan(
            "usage.calls = { label = \"a\", price = \"1\", per = \"1 min\", round = \"30/60\" }"
        )),
        codes::BOOK_INVALID_VALUE
    );
    assert_eq!(
        book_code(&HEADER.replace("EUR", "USD")),
        codes::BOOK_INVALID_VALUE
    );
}

#[test]
fn book_duplicate() {
    let a = (
        "book.toml".to_owned(),
        plan("recurring.b = { label = \"a\", amount = \"1\" }").into_bytes(),
    );
    let b = (
        "plans/again.toml".to_owned(),
        b"[plan.p]\nname = \"P\"\ntax = \"standard\"\n".to_vec(),
    );
    assert_eq!(compile(&[a, b]).unwrap_err().code, codes::BOOK_DUPLICATE);
}

#[test]
fn reference_duplicate_and_measure_refusals_carry_a_fix() {
    for toml in [
        plan("included = [\"nope\"]"),
        plan(
            "usage.mixed = { label = \"a\", kinds = [\"calls\", \"sms\"], price = \"1\", per = \"1\", round = \"none\" }",
        ),
        plan(
            "usage.a = { label = \"a\", kinds = [\"calls\"], price = \"1\", per = \"1 min\", round = \"60/60\" }\nusage.b = { label = \"b\", kinds = [\"calls\"], price = \"1\", per = \"1 min\", round = \"60/60\" }",
        ),
    ] {
        let r = inline(&toml).unwrap_err();
        assert!(r.fix.is_some(), "{} without a fix", r.code);
    }
}

#[test]
fn book_reference() {
    assert_eq!(
        book_code(&plan("included = [\"nope\"]")),
        codes::BOOK_REFERENCE
    );
    assert_eq!(
        book_code(&format!(
            "{HEADER}\n[plan.p]\nname = \"P\"\ntax = \"reduced\"\n"
        )),
        codes::BOOK_REFERENCE
    );
}

#[test]
fn book_measure_mismatch() {
    assert_eq!(
        book_code(&plan(
            "usage.mixed = { label = \"a\", kinds = [\"calls\", \"sms\"], price = \"1\", per = \"1\", round = \"none\" }"
        )),
        codes::BOOK_MEASURE_MISMATCH
    );
}

#[test]
fn book_negative_price() {
    assert_eq!(
        book_code(&plan("recurring.b = { label = \"a\", amount = \"-1.00\" }")),
        codes::BOOK_NEGATIVE_PRICE
    );
}

#[test]
fn book_limit() {
    assert_eq!(
        book_code(&plan(
            "recurring.b = { label = \"a\", amount = \"10000000000000\" }"
        )),
        codes::BOOK_LIMIT
    );
    let huge = vec![b' '; (1 << 20) + 1];
    assert_eq!(
        compile(&[("book.toml".into(), huge)]).unwrap_err().code,
        codes::BOOK_LIMIT
    );
    let many: Vec<_> = (0..300)
        .map(|i| (format!("f{i}.toml"), Vec::new()))
        .collect();
    assert_eq!(compile(&many).unwrap_err().code, codes::BOOK_LIMIT);
}

#[test]
fn book_eu_cap_names_the_rule() {
    let toml = format!(
        "{HEADER}\n[kind.eu]\nlabel = \"EU\"\nmeasure = \"seconds\"\neu = \"call\"\n[plan.p]\nname = \"P\"\ntax = \"standard\"\nusage.eu = {{ label = \"EU\", price = \"0.29\", per = \"1 min\", round = \"60/60\" }}\n"
    );
    let r = inline(&toml).unwrap_err();
    assert_eq!(r.code, codes::BOOK_EU_CAP);
    assert!(r.message.contains(telco_core::rules::EU_INTRA_EU_CAP.id));
    // 0.22 gross is 0.1849 net: under the cap.
    assert!(inline(&toml.replace("0.29", "0.22")).is_ok());
}

fn fibre() -> telco_core::PriceBook {
    common::book("example-fibre")
}

fn sub() -> Subscription {
    Subscription {
        window: None,
        plan: "glasfaser-1000".into(),
        start: date!(2026 - 10 - 01),
        end: None,
    }
}

fn state() -> PeriodState {
    PeriodState::new(Period::new(2026, 11).unwrap())
}

fn call(id: &str, kind: &str, day: time::Date, q: u64) -> UsageRecord {
    UsageRecord {
        id: id.into(),
        kind: kind.into(),
        date: day,
        quantity: q,
    }
}

fn rate_code(sub: &Subscription, usage: &[UsageRecord]) -> &'static str {
    rate(&fibre(), sub, &state(), usage).unwrap_err().code
}

#[test]
fn rate_unknown_plan() {
    let s = Subscription {
        window: None,
        plan: "nope".into(),
        ..sub()
    };
    assert_eq!(rate_code(&s, &[]), codes::RATE_UNKNOWN_PLAN);
}

#[test]
fn rate_unknown_and_unpriced_kind() {
    assert_eq!(
        rate_code(&sub(), &[call("a", "nope", date!(2026 - 11 - 02), 1)]),
        codes::RATE_UNKNOWN_KIND
    );
    let mobile = common::book("example-mobile");
    let s = Subscription {
        window: None,
        plan: "daten-flex".into(),
        start: date!(2026 - 01 - 01),
        end: None,
    };
    let r = rate(
        &mobile,
        &s,
        &state(),
        &[call("a", "sms", date!(2026 - 11 - 02), 1)],
    )
    .unwrap_err();
    assert_eq!(r.code, codes::RATE_UNPRICED_KIND);
}

#[test]
fn rate_outside_period_names_the_record() {
    let r = rate(
        &fibre(),
        &sub(),
        &state(),
        &[call("late", "calls-mobile", date!(2026 - 12 - 01), 1)],
    )
    .unwrap_err();
    assert_eq!(r.code, codes::RATE_OUTSIDE_PERIOD);
    assert_eq!(r.at.as_deref(), Some("late"));
    let ended = Subscription {
        window: None,
        end: Some(date!(2026 - 11 - 10)),
        ..sub()
    };
    assert_eq!(
        rate_code(
            &ended,
            &[call("a", "calls-mobile", date!(2026 - 11 - 11), 1)]
        ),
        codes::RATE_OUTSIDE_PERIOD
    );
}

#[test]
fn rate_duplicate_and_empty_ids() {
    let d = date!(2026 - 11 - 02);
    assert_eq!(
        rate_code(
            &sub(),
            &[
                call("a", "calls-mobile", d, 1),
                call("a", "calls-mobile", d, 2)
            ]
        ),
        codes::RATE_DUPLICATE_USAGE
    );
    assert_eq!(
        rate_code(&sub(), &[call("", "calls-mobile", d, 1)]),
        codes::RATE_EMPTY_ID
    );
}

#[test]
fn rate_out_of_order() {
    let first = rate(
        &fibre(),
        &sub(),
        &state(),
        &[call("b", "calls-mobile", date!(2026 - 11 - 10), 60)],
    )
    .unwrap();
    let r = rate(
        &fibre(),
        &sub(),
        &first.state,
        &[call("a", "calls-mobile", date!(2026 - 11 - 09), 60)],
    )
    .unwrap_err();
    assert_eq!(r.code, codes::RATE_OUT_OF_ORDER);
}

#[test]
fn rate_no_tax_rate() {
    let s = Subscription {
        window: None,
        start: date!(2006 - 01 - 01),
        ..sub()
    };
    let r = rate(
        &fibre(),
        &s,
        &PeriodState::new(Period::new(2006, 3).unwrap()),
        &[],
    )
    .unwrap_err();
    assert_eq!(r.code, codes::RATE_NO_TAX_RATE);
}

#[test]
fn rate_overflow() {
    let r = rate(
        &fibre(),
        &sub(),
        &state(),
        &[call("x", "calls-mobile", date!(2026 - 11 - 02), u64::MAX)],
    )
    .unwrap_err();
    assert_eq!(r.code, codes::RATE_OVERFLOW);
}

#[test]
fn rate_invalid_subscription() {
    let s = Subscription {
        window: None,
        end: Some(date!(2026 - 09 - 01)),
        ..sub()
    };
    assert_eq!(rate_code(&s, &[]), codes::RATE_INVALID_SUBSCRIPTION);
}

#[test]
fn input_invalid() {
    assert_eq!(
        "2026-13".parse::<Period>().unwrap_err().code,
        codes::INPUT_INVALID
    );
    assert_eq!(
        telco_core::period::parse_date("2026-02-30")
            .unwrap_err()
            .code,
        codes::INPUT_INVALID
    );
}

#[test]
fn totals_mixed_books_is_covered_in_totals_rs() {
    let _ = totals;
    assert!(codes::ALL.contains(&codes::TOTALS_MIXED_BOOKS));
}

#[test]
fn every_code_is_unique_and_documented() {
    let mut seen = std::collections::BTreeSet::new();
    for c in codes::ALL {
        assert!(seen.insert(*c), "duplicate code {c}");
    }
    let doc = include_str!("../../../site/content/docs/refusals.md");
    for c in codes::ALL {
        assert!(
            doc.contains(&format!("`{c}`")),
            "{c} is not documented in site/content/docs/refusals.md"
        );
    }
}
