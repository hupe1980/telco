//! Golden tests: a tariff author's statement of the bill lines a case must produce.

use rust_decimal::Decimal;
use serde::Serialize;

use crate::book::PriceBook;
use crate::money::{dec_str, eur};
use crate::period::Period;
use crate::rate::{PeriodState, Subscription, UsageRecord, rate};
use crate::refusal::Refusal;
use crate::totals::{Totals, totals};

/// One golden test from the book's `tests/` files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GoldenTest {
    /// The test's name.
    pub name: String,
    /// What is rated.
    pub subscription: Subscription,
    /// The period.
    pub period: Period,
    /// The usage.
    pub usage: Vec<UsageRecord>,
    /// The expected lines, in order.
    pub lines: Vec<ExpectedLine>,
    /// The expected totals, if stated.
    pub totals: Option<ExpectedTotals>,
}

/// One expected bill line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExpectedLine {
    /// The label.
    pub label: String,
    /// The amount.
    #[serde(with = "dec_str")]
    pub amount: Decimal,
}

/// Expected totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExpectedTotals {
    /// Gross.
    #[serde(with = "dec_str")]
    pub gross: Decimal,
    /// VAT.
    #[serde(with = "dec_str")]
    pub vat: Decimal,
    /// Net.
    #[serde(with = "dec_str")]
    pub net: Decimal,
}

/// The outcome of one golden test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GoldenResult {
    /// The test's name.
    pub name: String,
    /// Whether every line and total matched.
    pub passed: bool,
    /// One sentence per difference.
    pub diffs: Vec<String>,
    /// What rating produced, if it did not refuse.
    pub actual: Option<Totals>,
    /// Why rating refused, if it did.
    pub refusal: Option<Refusal>,
}

/// Runs every golden test of `book`.
pub fn run_golden(book: &PriceBook) -> Vec<GoldenResult> {
    book.tests().iter().map(|t| run_one(book, t)).collect()
}

/// Runs one golden test.
pub fn run_one(book: &PriceBook, test: &GoldenTest) -> GoldenResult {
    let outcome = rate(
        book,
        &test.subscription,
        &PeriodState::new(test.period),
        &test.usage,
    )
    .and_then(|r| totals(book, &r.charges));
    match outcome {
        Err(refusal) => GoldenResult {
            name: test.name.clone(),
            passed: false,
            diffs: vec![format!("rating refused: {}", refusal.message)],
            actual: None,
            refusal: Some(refusal),
        },
        Ok(actual) => {
            let diffs = compare(test, &actual);
            GoldenResult {
                name: test.name.clone(),
                passed: diffs.is_empty(),
                diffs,
                actual: Some(actual),
                refusal: None,
            }
        }
    }
}

fn compare(test: &GoldenTest, actual: &Totals) -> Vec<String> {
    let mut diffs = Vec::new();
    let n = test.lines.len().max(actual.lines.len());
    for i in 0..n {
        match (test.lines.get(i), actual.lines.get(i)) {
            (
                Some(ExpectedLine {
                    label: el,
                    amount: ea,
                }),
                Some(a),
            ) => {
                if *el != a.label || *ea != a.amount {
                    diffs.push(format!(
                        "line {}: expected „{el}“ {}, got „{}“ {}",
                        i + 1,
                        eur(*ea),
                        a.label,
                        eur(a.amount)
                    ));
                }
            }
            (
                Some(ExpectedLine {
                    label: el,
                    amount: ea,
                }),
                None,
            ) => {
                diffs.push(format!(
                    "line {}: expected „{el}“ {}, got no line",
                    i + 1,
                    eur(*ea)
                ));
            }
            (None, Some(a)) => {
                diffs.push(format!(
                    "line {}: unexpected „{}“ {}",
                    i + 1,
                    a.label,
                    eur(a.amount)
                ));
            }
            (None, None) => {}
        }
    }
    if let Some(t) = &test.totals {
        for (what, exp, got) in [
            ("gross", t.gross, actual.gross),
            ("VAT", t.vat, actual.vat),
            ("net", t.net, actual.net),
        ] {
            if exp != got {
                diffs.push(format!("{what}: expected {}, got {}", eur(exp), eur(got)));
            }
        }
    }
    diffs
}
