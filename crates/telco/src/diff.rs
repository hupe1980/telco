//! What a new version of a price book does to the bills, before anyone pays it.
//!
//! [`books`] rates the same scenarios under both versions and compares the gross: every
//! plan in a regular month (the seventh month of a contract starting on the first day of
//! the new book's version month — past the usual promotions and one-off charges) and
//! every golden test of the new book, which are the author's own representative
//! customers. Exact decimals, deterministic order: by size of the change, then name.

use rust_decimal::Decimal;
use serde::Serialize;
use time::{Date, Month};

use crate::book::PriceBook;
use crate::golden::{GoldenTest, run_one};
use crate::period::Period;
use crate::rate::Subscription;
use crate::{Prices, Refusal};

/// What one scenario costs under one book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase", tag = "outcome")]
pub enum Outcome {
    /// The gross amount.
    Gross {
        /// Euros.
        #[serde(with = "crate::money::cents")]
        amount: Decimal,
    },
    /// The plan is not in this book.
    Missing,
    /// Rating refused.
    Refused {
        /// The refusal code.
        code: &'static str,
        /// Why.
        message: String,
    },
}

impl Outcome {
    fn gross(&self) -> Option<Decimal> {
        match self {
            Self::Gross { amount } => Some(*amount),
            _ => None,
        }
    }
}

/// One scenario under both books.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Case {
    /// „Glasfaser 1000 · regulärer Monat" or the golden test's name.
    pub name: String,
    /// The plan.
    pub plan: String,
    /// The month rated.
    pub period: Period,
    /// Under the old book.
    pub old: Outcome,
    /// Under the new book.
    pub new: Outcome,
    /// New minus old, when both rated.
    #[serde(with = "crate::money::opt_cents")]
    pub delta: Option<Decimal>,
}

/// The comparison of two versions of a book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BookDiff {
    /// `id@version` of the old book.
    pub old: String,
    /// `id@version` of the new book.
    pub new: String,
    /// Gross or net per book (amounts compared are gross in both cases).
    pub prices: (Prices, Prices),
    /// Plans only in the new book.
    pub plans_added: Vec<String>,
    /// Plans only in the old book.
    pub plans_removed: Vec<String>,
    /// Every scenario, largest change first.
    pub cases: Vec<Case>,
}

impl BookDiff {
    /// Scenarios that got dearer, cheaper, and that could not be compared.
    pub fn counts(&self) -> (usize, usize, usize) {
        let dearer = self
            .cases
            .iter()
            .filter(|c| c.delta.is_some_and(|d| d > Decimal::ZERO))
            .count();
        let cheaper = self
            .cases
            .iter()
            .filter(|c| c.delta.is_some_and(|d| d < Decimal::ZERO))
            .count();
        let open = self.cases.iter().filter(|c| c.delta.is_none()).count();
        (dearer, cheaper, open)
    }

    /// One German sentence.
    pub fn summary(&self) -> String {
        let (dearer, cheaper, open) = self.counts();
        let mut parts = Vec::new();
        if dearer > 0 {
            parts.push(format!(
                "{dearer} {} teurer",
                if dearer == 1 { "Fall" } else { "Fälle" }
            ));
        }
        if cheaper > 0 {
            parts.push(format!("{cheaper} günstiger"));
        }
        if open > 0 {
            parts.push(format!("{open} nicht vergleichbar"));
        }
        if !self.plans_added.is_empty() {
            parts.push(format!("{} neu", plural_plans(self.plans_added.len())));
        }
        if !self.plans_removed.is_empty() {
            parts.push(format!(
                "{} entfallen",
                plural_plans(self.plans_removed.len())
            ));
        }
        if parts.is_empty() {
            "Keine Änderung an den Rechnungen.".to_owned()
        } else {
            let mut s = parts.join(", ");
            s.push('.');
            s
        }
    }
}

fn plural_plans(n: usize) -> String {
    if n == 1 {
        "1 Tarif".to_owned()
    } else {
        format!("{n} Tarife")
    }
}

fn outcome(book: &PriceBook, test: &GoldenTest) -> Outcome {
    if book.plan(&test.subscription.plan).is_none() {
        return Outcome::Missing;
    }
    let r = run_one(book, test);
    match (r.actual, r.refusal) {
        (Some(t), _) => Outcome::Gross { amount: t.gross },
        (None, Some(Refusal { code, message, .. })) => Outcome::Refused { code, message },
        (None, None) => Outcome::Missing,
    }
}

/// The first day of the book's version month (`2026-11`), or of 2026-01.
fn anchor(book: &PriceBook) -> Date {
    let v = book.version();
    let parsed = v
        .split_once('-')
        .and_then(|(y, m)| Some((y.parse::<i32>().ok()?, m.get(..2)?.parse::<u8>().ok()?)))
        .and_then(|(y, m)| Date::from_calendar_date(y, Month::try_from(m).ok()?, 1).ok());
    parsed.unwrap_or(time::macros::date!(2026 - 01 - 01))
}

fn regular_month(plan: &str, label: &str, start: Date) -> GoldenTest {
    let mut period = Period::containing(start);
    for _ in 0..6 {
        period = period.next();
    }
    GoldenTest {
        name: format!("{label} · regulärer Monat"),
        subscription: Subscription {
            plan: plan.to_owned(),
            start,
            end: None,
            window: None,
        },
        period,
        usage: Vec::new(),
        lines: Vec::new(),
        totals: None,
    }
}

/// Compares `old` and `new` on every plan's regular month and every golden test of `new`.
pub fn books(old: &PriceBook, new: &PriceBook) -> BookDiff {
    let start = anchor(new);
    let mut plans: Vec<(String, String)> = new
        .plans()
        .map(|(id, p)| (id.to_owned(), p.name.clone()))
        .collect();
    let plans_added: Vec<String> = plans
        .iter()
        .filter(|(id, _)| old.plan(id).is_none())
        .map(|(id, _)| id.clone())
        .collect();
    let plans_removed: Vec<String> = old
        .plans()
        .filter(|(id, _)| new.plan(id).is_none())
        .map(|(id, _)| id.to_owned())
        .collect();
    for id in &plans_removed {
        if let Some(p) = old.plan(id) {
            plans.push((id.clone(), p.name.clone()));
        }
    }
    let scenarios: Vec<GoldenTest> = plans
        .iter()
        .map(|(id, name)| regular_month(id, name, start))
        .chain(new.tests().iter().map(|t| {
            let mut t = t.clone();
            if let Some((_, name)) = plans.iter().find(|(id, _)| *id == t.subscription.plan) {
                t.name = format!("{} ({name})", t.name);
            }
            t
        }))
        .collect();
    let mut cases: Vec<Case> = scenarios
        .iter()
        .map(|t| {
            let o = outcome(old, t);
            let n = outcome(new, t);
            let delta = o.gross().zip(n.gross()).map(|(a, b)| b - a);
            Case {
                name: t.name.clone(),
                plan: t.subscription.plan.clone(),
                period: t.period,
                old: o,
                new: n,
                delta,
            }
        })
        .collect();
    cases.sort_by(|a, b| {
        let size = |c: &Case| c.delta.map_or(Decimal::MAX, |d| d.abs());
        size(b).cmp(&size(a)).then_with(|| a.name.cmp(&b.name))
    });
    BookDiff {
        old: format!("{}@{}", old.id(), old.version()),
        new: format!("{}@{}", new.id(), new.version()),
        prices: (old.prices(), new.prices()),
        plans_added,
        plans_removed,
        cases,
    }
}
