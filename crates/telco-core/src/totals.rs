//! [`totals()`]: charges become rounded bill lines and a VAT breakdown.

use std::collections::BTreeMap;

use billing::{AmountScale, Percent, Vat, split_gross};
use rust_decimal::Decimal;
use serde::Serialize;
use time::Date;

use crate::book::{PriceBook, Prices};
use crate::money::{cents, dec_str, round_line};
use crate::period::date_str;
use crate::rate::{Charge, ChargeKind};
use crate::refusal::{Refusal, codes};
use crate::units::human;

/// One bill line: rounded once, with the charges it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    /// The German label, with the billable quantity for usage („Anrufe … (13 Min.)").
    pub label: String,
    /// The amount, rounded once to the cent, half away from zero.
    #[serde(with = "cents")]
    pub amount: Decimal,
    /// The VAT rate in percent.
    #[serde(with = "dec_str")]
    pub rate: Decimal,
    /// What kind of charge.
    pub kind: ChargeKind,
    /// The price-book item.
    pub item: String,
    /// First day covered.
    #[serde(with = "date_str")]
    pub from: Date,
    /// Last day covered.
    #[serde(with = "date_str")]
    pub to: Date,
    /// The ids of the charges behind this line.
    pub charges: Vec<String>,
}

/// Totals for one VAT rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RateTotal {
    /// The rate in percent.
    #[serde(with = "dec_str")]
    pub rate: Decimal,
    /// Net amount.
    #[serde(with = "cents")]
    pub net: Decimal,
    /// VAT.
    #[serde(with = "cents")]
    pub vat: Decimal,
    /// Gross amount.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

/// Bill lines and the VAT breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Totals {
    /// Whether line amounts include VAT.
    pub prices: Prices,
    /// The lines: recurring, one-off, discount, usage; within a kind by charge id.
    pub lines: Vec<Line>,
    /// One entry per VAT rate, ascending.
    pub by_rate: Vec<RateTotal>,
    /// Sum of net amounts.
    #[serde(with = "cents")]
    pub net: Decimal,
    /// Sum of VAT.
    #[serde(with = "cents")]
    pub vat: Decimal,
    /// Sum of gross amounts; `net + vat == gross` exactly.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

/// Turns charges into bill lines and totals.
///
/// Charges become lines — one per charge id, so batches of the same period merge — each
/// rounded once; included usage and usage fully covered by
/// an allowance produce no line (their charges keep the trace). In a gross book VAT is
/// extracted per rate from the gross line sum (`tax = round(gross × r / (100 + r))`); in
/// a net book it is computed per rate on the net line sum. Either way
/// `net + vat == gross` exactly.
///
/// ```
/// # use telco_core::{Period, PeriodState, Subscription, compile, rate, totals};
/// # let book = compile(&[("book.toml".to_owned(), br#"
/// # [book]
/// # id = "demo"
/// # version = "1"
/// # prices = "gross"
/// # currency = "EUR"
/// # [tax.standard]
/// # rates = [{ from = "2021-01-01", percent = "19" }]
/// # [plan.fibre]
/// # name = "Glasfaser"
/// # tax = "standard"
/// # recurring.base = { label = "Glasfaser 1000", amount = "49.99" }
/// # recurring.phone = { label = "Telefon-Flat", amount = "4.99" }
/// # recurring.router = { label = "Router", amount = "4.99" }
/// # "#.to_vec())])?;
/// # let sub = Subscription { window: None, plan: "fibre".into(), start: time::macros::date!(2026 - 01 - 01), end: None };
/// let rated = rate(&book, &sub, &PeriodState::new("2026-11".parse()?), &[])?;
/// let t = totals(&book, &rated.charges)?;
/// assert_eq!((t.gross.to_string(), t.vat.to_string(), t.net.to_string()),
///            ("59.97".into(), "9.58".into(), "50.39".into()));
/// # Ok::<(), telco_core::Refusal>(())
/// ```
pub fn totals(book: &PriceBook, charges: &[Charge]) -> Result<Totals, Refusal> {
    if let Some(c) = charges.iter().find(|c| c.trace.book_hash != book.hash()) {
        return Err(Refusal::new(
            codes::TOTALS_MIXED_BOOKS,
            "charges from a different price book cannot be totalled with this one",
        )
        .at(c.id.clone()));
    }
    totals_for(book.prices(), charges)
}

/// [`totals()`] for charges from several books that all price the same way (gross or
/// net) — a bill whose subscriptions pin different price-book versions.
pub fn totals_for(prices: Prices, charges: &[Charge]) -> Result<Totals, Refusal> {
    // Charges with the same id (same item, tier and tax segment) — for example usage
    // rated in several batches of one period — form one line, summed unrounded and
    // rounded once.
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    for c in charges {
        if c.kind == ChargeKind::Included {
            continue;
        }
        let units = c.quantity.map_or(0, |q| q.units);
        if let Some(&i) = index.get(c.id.as_str()) {
            let g = &mut groups[i];
            g.amount = g.amount.checked_add(c.amount).ok_or_else(overflow)?;
            g.units = g.units.checked_add(units).ok_or_else(overflow)?;
        } else {
            index.insert(&c.id, groups.len());
            groups.push(Group {
                first: c,
                amount: c.amount,
                units,
            });
        }
    }
    // A canonical order, independent of how charges were batched: by kind, then id.
    groups.sort_by(|a, b| (a.first.kind, &a.first.id).cmp(&(b.first.kind, &b.first.id)));
    let mut lines = Vec::new();
    for g in groups {
        let c = g.first;
        let label = match (c.kind, c.quantity) {
            (ChargeKind::Usage, Some(q)) => {
                if g.units == 0 {
                    continue;
                }
                format!("{} ({})", c.label, human(g.units, q.measure))
            }
            _ => c.label.clone(),
        };
        lines.push(Line {
            label,
            amount: round_line(g.amount),
            rate: c.rate,
            kind: c.kind,
            item: c.item.clone(),
            from: c.from,
            to: c.to,
            charges: vec![c.id.clone()],
        });
    }

    let mut sums: BTreeMap<Decimal, Decimal> = BTreeMap::new();
    for l in &lines {
        let s = sums.entry(l.rate.normalize()).or_insert(Decimal::ZERO);
        *s = s.checked_add(l.amount).ok_or_else(overflow)?;
    }
    let mut by_rate = Vec::new();
    for (rate, sum) in sums {
        let (net, vat, gross) = match prices {
            Prices::Gross => {
                let (net, vat) = extract(sum, rate)?;
                (net, vat, sum)
            }
            Prices::Net => {
                let vat = crate::money::vat_on_net(sum, rate).ok_or_else(|| {
                    Refusal::new(codes::RATE_OVERFLOW, format!("VAT on net at {rate} %"))
                })?;
                (sum, vat, sum.checked_add(vat).ok_or_else(overflow)?)
            }
        };
        by_rate.push(RateTotal {
            rate,
            net: round_line(net),
            vat: round_line(vat),
            gross: round_line(gross),
        });
    }
    let net = round_line(by_rate.iter().map(|r| r.net).sum());
    let vat = round_line(by_rate.iter().map(|r| r.vat).sum());
    let gross = round_line(by_rate.iter().map(|r| r.gross).sum());
    Ok(Totals {
        prices,
        lines,
        by_rate,
        net,
        vat,
        gross,
    })
}

/// Charges that form one line.
struct Group<'a> {
    first: &'a Charge,
    amount: Decimal,
    units: u64,
}

fn overflow() -> Refusal {
    Refusal::new(codes::RATE_OVERFLOW, "a total is out of range")
}

fn vat(rate: Decimal) -> Result<Vat, Refusal> {
    Vat::standard(Percent::new(rate))
        .map_err(|e| Refusal::new(codes::RATE_OVERFLOW, format!("VAT rate {rate}: {e}")))
}

fn extract(gross: Decimal, rate: Decimal) -> Result<(Decimal, Decimal), Refusal> {
    if rate.is_zero() {
        return Ok((gross, Decimal::ZERO));
    }
    let vat = vat(rate)?;
    let (net, tax) = split_gross(gross, &vat, AmountScale::EN16931)
        .map_err(|e| Refusal::new(codes::RATE_OVERFLOW, format!("VAT extraction: {e}")))?;
    Ok((net.to_decimal(), tax.to_decimal()))
}
