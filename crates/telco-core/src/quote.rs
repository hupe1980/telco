//! What a plan will cost before anyone signs: the first bill and the next one, composed
//! by the same function that will bill them ([`crate::bill::compose`]), with every line's
//! „Warum?" sentence.
//!
//! A shop shows the sentence at the checkout — „Erste Rechnung 41,35 €, danach 29,97 € im
//! Monat" — without a second price list and without linking this crate: billd serves it
//! (`GET /quote`), the CLI prints it (`telco price quote`).
//!
//! ```
//! use telco_core::quote::PlanRef;
//!
//! let r: PlanRef = "example-fibre@2026-11/glasfaser-1000".parse().unwrap();
//! assert_eq!(r.book_reference(), "example-fibre@2026-11");
//! // telco_core::quote::quote(&book, &r.plan, start) composes the bills.
//! ```

use std::fmt;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::Serialize;
use time::Date;

use crate::bill::{BillCharge, BillInput, PlanSlice, SubscriptionInput, compose};
use crate::book::{PriceBook, Prices};
use crate::money::{cents, eur};
use crate::period::{Period, date_str};
use crate::refusal::{Refusal, codes};

/// `book@version/plan`: the stable address a seller's catalogue names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlanRef {
    /// The book's id.
    pub book: String,
    /// The pinned version.
    pub version: String,
    /// The plan's id in that book.
    pub plan: String,
}

impl PlanRef {
    /// The book reference, `id@version`.
    #[must_use]
    pub fn book_reference(&self) -> String {
        format!("{}@{}", self.book, self.version)
    }
}

impl fmt::Display for PlanRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}/{}", self.book, self.version, self.plan)
    }
}

impl FromStr for PlanRef {
    type Err = Refusal;

    fn from_str(s: &str) -> Result<Self, Refusal> {
        let bad = || {
            Refusal::new(
                codes::INPUT_INVALID,
                "Die Tarifreferenz ist ungültig.",
            )
            .fix("Tarif als buch@version/tarif angeben, zum Beispiel example-fibre@2026-11/glasfaser-1000.")
        };
        let (book, rest) = s.split_once('@').ok_or_else(bad)?;
        let (version, plan) = rest.split_once('/').ok_or_else(bad)?;
        let ok = |p: &str| {
            !p.is_empty()
                && p.len() <= 64
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        if ![book, version, plan].iter().all(|p| ok(p)) {
            return Err(bad());
        }
        Ok(Self {
            book: book.to_owned(),
            version: version.to_owned(),
            plan: plan.to_owned(),
        })
    }
}

/// One line of a quoted bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuotedLine {
    /// The label as the bill prints it.
    pub label: String,
    /// The amount, rounded once to the cent.
    #[serde(with = "cents")]
    pub amount: Decimal,
    /// First day covered.
    #[serde(with = "date_str")]
    pub from: Date,
    /// Last day covered.
    #[serde(with = "date_str")]
    pub to: Date,
    /// Why, one German sentence per charge behind the line.
    pub why: Vec<String>,
}

/// A bill as it will be composed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuotedBill {
    /// The month billed.
    pub period: Period,
    /// The lines.
    pub lines: Vec<QuotedLine>,
    /// Net.
    #[serde(with = "cents")]
    pub net: Decimal,
    /// VAT.
    #[serde(with = "cents")]
    pub vat: Decimal,
    /// Gross: what the customer pays.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

/// What a plan will cost from `start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Quote {
    /// `book@version/plan`.
    pub plan: String,
    /// The plan's name.
    pub name: String,
    /// The first day of service.
    #[serde(with = "date_str")]
    pub start: Date,
    /// Gross or net prices, from the book.
    pub prices: Prices,
    /// The first bill: the month service begins in, from `start`, with one-off charges.
    pub first: QuotedBill,
    /// The bill after it.
    pub next: QuotedBill,
    /// The monthly price from the next bill on, one step per change (a discount that
    /// ends), until it settles — followed for at most [`HORIZON`] months.
    pub steps: Vec<Step>,
    /// „Erste Rechnung 41,35 €, danach 29,97 € im Monat, ab März 2027 59,97 €."
    pub sentence: String,
}

/// How far the monthly price is followed: three years, the longest term a business
/// contract usually has.
pub const HORIZON: u32 = 36;

/// From `from` on, a month costs `gross` (without usage).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    /// The first month at this price.
    pub from: Period,
    /// Its gross.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

fn quoted(c: &crate::bill::Composed) -> QuotedBill {
    let why = |ids: &[String]| {
        ids.iter()
            .filter_map(|id| c.charges.iter().find(|b| &b.charge.id == id))
            .map(|b| b.charge.explanation.clone())
            .collect()
    };
    QuotedBill {
        period: c.period,
        lines: c
            .totals
            .lines
            .iter()
            .map(|l| QuotedLine {
                label: l.label.clone(),
                amount: l.amount,
                from: l.from,
                to: l.to,
                why: why(&l.charges),
            })
            .collect(),
        net: c.totals.net,
        vat: c.totals.vat,
        gross: c.totals.gross,
    }
}

/// The first bill and the next of `plan` in `book`, for service from `start`.
///
/// The same composition that seals a bill: the first is the month `start` falls in
/// (billed from `start`), the next is the month after, corrected against the first.
///
/// # Errors
/// [`codes::RATE_UNKNOWN_PLAN`] when the book has no such plan; any refusal of the
/// composition (a plan that does not rate).
pub fn quote(book: &PriceBook, plan: &str, start: Date) -> Result<Quote, Refusal> {
    let name = book
        .plan(plan)
        .ok_or_else(|| {
            Refusal::new(
                codes::RATE_UNKNOWN_PLAN,
                format!("plan „{plan}“ is not in book {}", book.id()),
            )
            .at(plan.to_owned())
            .fix("name a plan the book has; GET /price-books/{book} lists them")
        })?
        .name
        .clone();
    let sub = SubscriptionInput {
        id: "quote".to_owned(),
        active_from: Some(start),
        ends_on: None,
        slices: vec![PlanSlice {
            plan: plan.to_owned(),
            book_version: book.version().to_owned(),
            from: start,
            to: None,
        }],
    };
    let books = |v: &str| (v == book.version()).then_some(book);
    let subs = std::slice::from_ref(&sub);
    let first_period = Period::containing(start);
    let compose_month = |period, billed_previous: &[BillCharge]| {
        compose(
            &books,
            &BillInput {
                period,
                subscriptions: subs,
                usage: &[],
                billed_previous,
            },
        )
    };
    let next_period = first_period.next();
    if next_period == first_period {
        return Err(Refusal::new(
            codes::INPUT_INVALID,
            "Für diesen Beginn gibt es keinen darstellbaren Folgemonat.",
        ));
    }
    let mut current = compose_month(first_period, &[])?;
    let first = quoted(&current);
    let next_month = |previous: &crate::bill::Composed| {
        let billed: Vec<_> = previous
            .charges
            .iter()
            .filter(|c| c.month == previous.period)
            .cloned()
            .collect();
        compose_month(previous.period.next(), &billed)
    };
    current = next_month(&current)?;
    let next = quoted(&current);
    let mut steps = vec![Step {
        from: current.period,
        gross: current.totals.gross,
    }];
    for _ in 1..HORIZON {
        if current.period.next() == current.period {
            break;
        }
        let previous_gross = current.totals.gross;
        current = next_month(&current)?;
        if current.totals.gross != previous_gross {
            steps.push(Step {
                from: current.period,
                gross: current.totals.gross,
            });
        }
    }
    let mut sentence = if steps.len() == 1 && first.gross == next.gross {
        format!("{} im Monat", eur(next.gross))
    } else {
        format!(
            "Erste Rechnung {}, danach {} im Monat",
            eur(first.gross),
            eur(next.gross)
        )
    };
    for s in steps.iter().skip(1) {
        sentence.push_str(", ab ");
        sentence.push_str(&s.from.german());
        sentence.push(' ');
        sentence.push_str(&eur(s.gross));
    }
    sentence.push('.');
    Ok(Quote {
        plan: format!("{}@{}/{plan}", book.id(), book.version()),
        name,
        start,
        prices: book.prices(),
        first,
        next,
        steps,
        sentence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_reference_reads_and_prints() {
        let r: PlanRef = "example-fibre@2026-11/fibre-1000".parse().unwrap();
        assert_eq!(
            (r.book.as_str(), r.version.as_str(), r.plan.as_str()),
            ("example-fibre", "2026-11", "fibre-1000")
        );
        assert_eq!(r.to_string(), "example-fibre@2026-11/fibre-1000");
        assert_eq!(r.book_reference(), "example-fibre@2026-11");
        for bad in [
            "",
            "example-fibre",
            "example-fibre@2026-11",
            "a@/b",
            "a@b/",
            "a@b/c d",
            "a@b/../c/d",
        ] {
            assert!(bad.parse::<PlanRef>().is_err(), "{bad}");
        }
    }
}
