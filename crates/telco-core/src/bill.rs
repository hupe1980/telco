//! Bill composition: what a billing account owes for a month, computed from the facts.
//!
//! The bill for month M carries, per subscription:
//!
//! - **advance**: M's recurring, one-off and discount charges, for the days the
//!   subscription is active in M under each plan assignment;
//! - **correction**: month M−1 re-rated with today's facts, minus what M−1's bill charged
//!   — so a plan change, a termination or a late activation settles itself;
//! - **usage**: the usage dated in M−1, in arrears.
//!
//! The open bill is the same composition for the next month, without sealing.
//!
//! ```
//! use telco_core::bill::{BillInput, PlanSlice, SubscriptionInput, compose};
//! use time::macros::date;
//!
//! # let book = telco_core::compile(&[("book.toml".to_owned(), br#"
//! # [book]
//! # id = "fibre"
//! # version = "2026-11"
//! # prices = "gross"
//! # currency = "EUR"
//! # [tax.standard]
//! # rates = [{ from = "2021-01-01", percent = "19" }]
//! # [plan.g1000]
//! # name = "Glasfaser 1000"
//! # tax = "standard"
//! # recurring.base = { label = "Glasfaser 1000", amount = "49.99" }
//! # [plan.g2000]
//! # name = "Glasfaser 2000"
//! # tax = "standard"
//! # recurring.base = { label = "Glasfaser 2000", amount = "59.99" }
//! # "#.to_vec())])?;
//! let books = |version: &str| (version == "2026-11").then_some(&book);
//! // Billed in advance for November on the old plan; changed on 16 November.
//! let sub = SubscriptionInput {
//!     id: "s1".into(),
//!     active_from: Some(date!(2026 - 10 - 01)),
//!     ends_on: None,
//!     slices: vec![
//!         PlanSlice { plan: "g1000".into(), book_version: "2026-11".into(), from: date!(2026 - 10 - 01), to: Some(date!(2026 - 11 - 16)) },
//!         PlanSlice { plan: "g2000".into(), book_version: "2026-11".into(), from: date!(2026 - 11 - 16), to: None },
//!     ],
//! };
//! // November was sealed on 1 November, before the change: the old plan, open-ended.
//! let before = SubscriptionInput { slices: vec![PlanSlice { to: None, ..sub.slices[0].clone() }], ..sub.clone() };
//! let november = compose(&books, &BillInput { period: "2026-11".parse()?, subscriptions: &[before], usage: &[], billed_previous: &[] })?;
//! let december = compose(&books, &BillInput { period: "2026-12".parse()?, subscriptions: &[sub], usage: &[], billed_previous: &november.charges })?;
//! let lines: Vec<(String, String)> = december.totals.lines.iter().map(|l| (l.label.clone(), l.amount.to_string())).collect();
//! assert_eq!(lines, [
//!     ("Glasfaser 2000".into(), "59.99".into()),
//!     // 15 days at 49,99 € and 15 at 59,99 € instead of a month at 49,99 €: one net line.
//!     ("Korrektur November 2026: Glasfaser 2000".into(), "5.00".into()),
//! ]);
//! # Ok::<(), telco_core::Refusal>(())
//! ```

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::Date;

use crate::book::{PriceBook, Prices};
use crate::money::eur;
use crate::period::{Period, date_str, opt_date_str};
use crate::rate::{Charge, PeriodState, Subscription, UsageRecord, Window, rate};
use crate::refusal::{Refusal, codes};
use crate::totals::{Totals, totals_for};

/// One plan assignment of a subscription: `[from, to)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSlice {
    /// The plan id.
    pub plan: String,
    /// The pinned price-book version.
    pub book_version: String,
    /// The first day.
    #[serde(with = "date_str")]
    pub from: Date,
    /// The day after the last day; `None` while open.
    #[serde(default, with = "opt_date_str")]
    pub to: Option<Date>,
}

/// What composition needs to know about a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionInput {
    /// The subscription's id.
    pub id: String,
    /// The day it was activated; `None` if never (nothing is billed).
    #[serde(default, with = "opt_date_str")]
    pub active_from: Option<Date>,
    /// The last day, if it ends.
    #[serde(default, with = "opt_date_str")]
    pub ends_on: Option<Date>,
    /// Its plan assignments.
    pub slices: Vec<PlanSlice>,
}

/// A usage record of a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageInput {
    /// The subscription's id.
    pub subscription: String,
    /// The record.
    pub record: UsageRecord,
}

/// Why a charge is on the bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineKind {
    /// The month's charges, in advance.
    Advance,
    /// The previous month re-rated, minus what was billed for it.
    Correction,
    /// The previous month's usage, in arrears.
    Usage,
}

/// A charge on a bill, with the subscription, month and price-book version it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BillCharge {
    /// The subscription's id.
    pub subscription: String,
    /// The month the charge is for.
    pub month: Period,
    /// Why it is on the bill.
    pub kind: LineKind,
    /// `kind/item/rate`: what a correction compares across bills. Charges of one item
    /// at one VAT rate are compared as a sum, so a plan change shows the net change of
    /// the base fee as one line and leaves unchanged items off the bill.
    pub key: String,
    /// The plan.
    pub plan: String,
    /// The price-book version.
    pub book_version: String,
    /// The priced charge with its trace and explanation.
    pub charge: Charge,
}

/// The input of one composition.
#[derive(Debug, Clone, Copy)]
pub struct BillInput<'a> {
    /// The month billed.
    pub period: Period,
    /// The account's subscriptions.
    pub subscriptions: &'a [SubscriptionInput],
    /// The usage dated in the previous month.
    pub usage: &'a [UsageInput],
    /// The charges the previous month's bill carried for the previous month (advance and
    /// corrections).
    pub billed_previous: &'a [BillCharge],
}

/// A composed bill, not yet sealed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Composed {
    /// The month billed.
    pub period: Period,
    /// Gross or net, from the books used.
    pub prices: Prices,
    /// Every charge, in a deterministic order.
    pub charges: Vec<BillCharge>,
    /// Lines and VAT.
    pub totals: Totals,
}

impl Composed {
    /// Whether the bill has nothing to bill.
    pub fn is_empty(&self) -> bool {
        self.charges.is_empty()
    }
}

/// Looks a price book up by version.
pub type Books<'a> = dyn Fn(&str) -> Option<&'a PriceBook> + 'a;

struct Ctx<'a, 'b> {
    books: &'b Books<'a>,
    prices: Option<Prices>,
}

impl<'a> Ctx<'a, '_> {
    fn book(&mut self, version: &str) -> Result<&'a PriceBook, Refusal> {
        let book = (self.books)(version).ok_or_else(|| {
            Refusal::new(
                codes::BILL_UNKNOWN_BOOK,
                format!("price-book version „{version}“ is not loaded"),
            )
            .at(version.to_owned())
            .fix("load the book version the plan assignment pins")
        })?;
        match self.prices {
            Some(p) if p != book.prices() => Err(Refusal::new(
                codes::BILL_MIXED_PRICES,
                "one bill cannot mix gross and net price books",
            )
            .at(version.to_owned())),
            _ => {
                self.prices = Some(book.prices());
                Ok(book)
            }
        }
    }
}

/// The days of `slice` in `month` while the subscription is active.
fn window(s: &SubscriptionInput, start: Date, slice: &PlanSlice, month: Period) -> Option<Window> {
    let from = slice.from.max(start).max(month.first_day());
    let mut to = month.last_day();
    if let Some(t) = slice.to {
        to = to.min(t.previous_day()?);
    }
    if let Some(e) = s.ends_on {
        to = to.min(e);
    }
    (from <= to).then_some(Window { from, to })
}

fn sorted_slices(s: &SubscriptionInput) -> Vec<&PlanSlice> {
    let mut slices: Vec<&PlanSlice> = s.slices.iter().collect();
    slices.sort_by_key(|p| p.from);
    slices
}

/// The fixed charges (recurring, one-off, discounts) of `s` for `month`, per slice.
fn fixed(
    ctx: &mut Ctx<'_, '_>,
    s: &SubscriptionInput,
    start: Date,
    month: Period,
) -> Result<Vec<BillCharge>, Refusal> {
    let mut out = Vec::new();
    for slice in sorted_slices(s) {
        let Some(w) = window(s, start, slice, month) else {
            continue;
        };
        let book = ctx.book(&slice.book_version)?;
        let sub = Subscription {
            plan: slice.plan.clone(),
            start,
            end: s.ends_on,
            window: Some(w),
        };
        for mut charge in rate(book, &sub, &PeriodState::new(month), &[])?.charges {
            let key = correction_key(&charge);
            charge.id = format!(
                "advance/{}/{}@{}/{}",
                s.id, slice.plan, slice.book_version, charge.id
            );
            out.push(BillCharge {
                subscription: s.id.clone(),
                month,
                kind: LineKind::Advance,
                key,
                plan: slice.plan.clone(),
                book_version: slice.book_version.clone(),
                charge,
            });
        }
    }
    Ok(out)
}

/// What corrections compare: the charge kind, the price-book item and the VAT rate.
fn correction_key(charge: &Charge) -> String {
    let kind = match charge.kind {
        crate::rate::ChargeKind::Recurring => "recurring",
        crate::rate::ChargeKind::OneOff => "one-off",
        crate::rate::ChargeKind::Discount => "discount",
        crate::rate::ChargeKind::Usage => "usage",
        crate::rate::ChargeKind::Included => "included",
    };
    format!("{kind}/{}/{}", charge.item, charge.rate.normalize())
}

fn correction(
    s: &SubscriptionInput,
    previous: Period,
    key: &str,
    rerated: &[BillCharge],
    billed: &[&BillCharge],
) -> Option<BillCharge> {
    let new: Decimal = rerated.iter().map(|c| c.charge.amount).sum();
    let old: Decimal = billed.iter().map(|c| c.charge.amount).sum();
    let delta = new - old;
    if delta.is_zero() {
        return None;
    }
    let base = rerated.last().or_else(|| billed.first().copied())?;
    let mut charge = base.charge.clone();
    let label = base
        .charge
        .label
        .trim_start_matches(&format!("Korrektur {}: ", previous.german()))
        .to_owned();
    charge.amount = delta;
    charge.id = format!("correction/{}/{key}", s.id);
    charge.label = format!("Korrektur {}: {label}", previous.german());
    charge.quantity = None;
    let now: Vec<&str> = rerated
        .iter()
        .map(|r| r.charge.explanation.as_str())
        .collect();
    charge.explanation = match (now.is_empty(), old.is_zero()) {
        (false, false) => format!(
            "{} Berechnet waren {}; neu berechnet {}, Differenz {}.",
            now.join(" "),
            eur(old),
            eur(new),
            eur(delta)
        ),
        (false, true) => format!("Nachberechnung: {}", now.join(" ")),
        (true, _) => format!(
            "„{label}“ ist für {} nicht mehr geschuldet; die berechneten {} werden gutgeschrieben.",
            previous.german(),
            eur(old)
        ),
    };
    Some(BillCharge {
        subscription: s.id.clone(),
        month: previous,
        kind: LineKind::Correction,
        key: key.to_owned(),
        plan: base.plan.clone(),
        book_version: base.book_version.clone(),
        charge,
    })
}

fn usage(
    ctx: &mut Ctx<'_, '_>,
    s: &SubscriptionInput,
    start: Date,
    previous: Period,
    records: &[&UsageInput],
) -> Result<Vec<BillCharge>, Refusal> {
    let mut out = Vec::new();
    let mut covered = 0;
    for (i, slice) in sorted_slices(s).into_iter().enumerate() {
        let Some(w) = window(s, start, slice, previous) else {
            continue;
        };
        let recs: Vec<UsageRecord> = records
            .iter()
            .filter(|u| u.record.date >= w.from && u.record.date <= w.to)
            .map(|u| u.record.clone())
            .collect();
        if recs.is_empty() {
            continue;
        }
        covered += recs.len();
        let book = ctx.book(&slice.book_version)?;
        let sub = Subscription {
            plan: slice.plan.clone(),
            start,
            end: s.ends_on,
            window: Some(w),
        };
        let mut state = PeriodState::new(previous);
        state.fixed_emitted = true;
        for mut charge in rate(book, &sub, &state, &recs)?.charges {
            let key = correction_key(&charge);
            charge.id = format!("usage/{}/{i:02}/{}", s.id, charge.id);
            out.push(BillCharge {
                subscription: s.id.clone(),
                month: previous,
                kind: LineKind::Usage,
                key,
                plan: slice.plan.clone(),
                book_version: slice.book_version.clone(),
                charge,
            });
        }
    }
    if covered != records.len() {
        let stray = records
            .iter()
            .find(|u| {
                sorted_slices(s).iter().all(|sl| {
                    window(s, start, sl, previous)
                        .is_none_or(|w| u.record.date < w.from || u.record.date > w.to)
                })
            })
            .map(|u| u.record.id.clone())
            .unwrap_or_default();
        return Err(Refusal::new(
            codes::RATE_OUTSIDE_PERIOD,
            "a usage record falls on a day the subscription was not active",
        )
        .at(stray));
    }
    Ok(out)
}

/// Rate just the measured service month in arrears, using the same dated slices,
/// allowances, tier ordering and line rounding as a payable invoice.
pub fn compose_usage(books: &Books<'_>, input: &BillInput<'_>) -> Result<Composed, Refusal> {
    let mut ctx = Ctx {
        books,
        prices: None,
    };
    let mut charges = Vec::new();
    let mut subscriptions: Vec<_> = input.subscriptions.iter().collect();
    subscriptions.sort_by_key(|s| &s.id);
    for s in subscriptions {
        let records: Vec<_> = input
            .usage
            .iter()
            .filter(|u| u.subscription == s.id)
            .collect();
        if records.is_empty() {
            continue;
        }
        let start = s.active_from.ok_or_else(|| {
            Refusal::new(
                codes::RATE_OUTSIDE_PERIOD,
                "Verbrauch für einen inaktiven Anschluss.",
            )
        })?;
        charges.extend(usage(
            &mut ctx,
            s,
            start,
            input.period.previous(),
            &records,
        )?);
    }
    composed(input.period, ctx.prices, charges)
}

/// Composes the bill for `input.period`.
///
/// Pure and deterministic: subscriptions are processed by id, slices by date.
pub fn compose(books: &Books<'_>, input: &BillInput<'_>) -> Result<Composed, Refusal> {
    let mut subs: Vec<&SubscriptionInput> = input.subscriptions.iter().collect();
    subs.sort_by(|a, b| a.id.cmp(&b.id));
    let previous = input.period.previous();
    let mut ctx = Ctx {
        books,
        prices: None,
    };
    let mut charges = Vec::new();
    for s in subs {
        let Some(start) = s.active_from else { continue };
        charges.extend(fixed(&mut ctx, s, start, input.period)?);

        let mut rerated: BTreeMap<String, Vec<BillCharge>> = BTreeMap::new();
        for c in fixed(&mut ctx, s, start, previous)? {
            rerated.entry(c.key.clone()).or_default().push(c);
        }
        let mut billed: BTreeMap<&str, Vec<&BillCharge>> = BTreeMap::new();
        for c in input
            .billed_previous
            .iter()
            .filter(|c| c.subscription == s.id && c.month == previous && c.kind != LineKind::Usage)
        {
            billed.entry(c.key.as_str()).or_default().push(c);
        }
        let mut keys: Vec<&str> = rerated
            .keys()
            .map(String::as_str)
            .chain(billed.keys().copied())
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            let b = billed.get(key).map_or(&[][..], Vec::as_slice);
            let r = rerated.get(key).map_or(&[][..], Vec::as_slice);
            if let Some(c) = correction(s, previous, key, r, b) {
                charges.push(c);
            }
        }

        let records: Vec<&UsageInput> = input
            .usage
            .iter()
            .filter(|u| u.subscription == s.id)
            .collect();
        if !records.is_empty() {
            charges.extend(usage(&mut ctx, s, start, previous, &records)?);
        }
    }
    composed(input.period, ctx.prices, charges)
}

fn composed(
    period: Period,
    prices: Option<Prices>,
    charges: Vec<BillCharge>,
) -> Result<Composed, Refusal> {
    let prices = prices.unwrap_or(Prices::Gross);
    let plain: Vec<Charge> = charges.iter().map(|c| c.charge.clone()).collect();
    let totals = totals_for(prices, &plain)?;
    Ok(Composed {
        period,
        prices,
        charges,
        totals,
    })
}
