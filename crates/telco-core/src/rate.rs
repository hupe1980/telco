//! [`rate()`]: one subscription, one period, usage in — charges with traces out.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::Date;

use crate::book::{DiscountScope, DiscountValue, OneOffOn, Plan, PriceBook, TaxSchedule};
use crate::money::dec_str;
use crate::period::{Period, date_str, iso, opt_date_str};
use crate::refusal::{Refusal, codes};
use crate::trace::{self, AllowanceDraw, Days, MonthOf, Trace};
use crate::units::Measure;

/// What is rated: a plan from a start date, optionally until an end date (inclusive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    /// The plan id.
    pub plan: String,
    /// The first day of the contract.
    #[serde(with = "date_str")]
    pub start: Date,
    /// The last day of the contract, if it ends.
    #[serde(
        default,
        with = "opt_date_str",
        skip_serializing_if = "Option::is_none"
    )]
    pub end: Option<Date>,
    /// Bill only these days (inclusive), e.g. one plan assignment of the month. Start and
    /// end still decide discount months and one-off dates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
}

/// An inclusive range of days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    /// The first day.
    #[serde(with = "date_str")]
    pub from: Date,
    /// The last day.
    #[serde(with = "date_str")]
    pub to: Date,
}

/// One usage record, already attributed to the subscription and classified by kind.
///
/// It deliberately has no field for a destination number: rating needs the kind
/// (which carries the destination class), not the number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageRecord {
    /// Unique id (per rating call; the caller's record id).
    pub id: String,
    /// The usage kind id from the book.
    pub kind: String,
    /// The Europe/Berlin business date.
    #[serde(with = "date_str")]
    pub date: Date,
    /// Seconds, bytes or events, by the kind's measure.
    pub quantity: u64,
}

/// What earlier batches of the same period already used.
///
/// Start each period with [`PeriodState::new`] and pass the returned state to the next
/// batch. Batches must be chronological.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodState {
    /// The period this state belongs to.
    pub period: Period,
    /// Whether recurring, one-off and discount charges were already emitted.
    pub fixed_emitted: bool,
    /// Units drawn per allowance.
    pub allowance_used: BTreeMap<String, u64>,
    /// Billable units per usage charge (the tier position).
    pub cumulative: BTreeMap<String, u64>,
    /// The last usage record rated, for the chronology check.
    pub last: Option<UsageKey>,
}

impl PeriodState {
    /// A fresh state for `period`.
    pub fn new(period: Period) -> Self {
        Self {
            period,
            fixed_emitted: false,
            allowance_used: BTreeMap::new(),
            cumulative: BTreeMap::new(),
            last: None,
        }
    }
}

/// The ordering key of a usage record: date, then id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UsageKey {
    /// The business date.
    #[serde(with = "date_str")]
    pub date: Date,
    /// The record id.
    pub id: String,
}

/// What kind of charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChargeKind {
    /// A monthly charge for the period, billed in advance.
    Recurring,
    /// A one-off charge.
    OneOff,
    /// A discount on recurring charges.
    Discount,
    /// Priced usage, billed in arrears.
    Usage,
    /// Usage included in a flat: zero amount, kept for the trace.
    Included,
}

/// A quantity with its measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quantity {
    /// Base units (seconds, bytes, events).
    pub units: u64,
    /// The measure.
    pub measure: Measure,
}

/// One priced item, unrounded, with its trace and explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Charge {
    /// A deterministic id, unique within one rating result.
    pub id: String,
    /// What kind of charge.
    pub kind: ChargeKind,
    /// The price-book item id.
    pub item: String,
    /// The German label for the bill line.
    pub label: String,
    /// The amount, not yet rounded.
    #[serde(with = "dec_str")]
    pub amount: Decimal,
    /// The tax schedule id.
    pub tax: String,
    /// The VAT rate in percent.
    #[serde(with = "dec_str")]
    pub rate: Decimal,
    /// The first day covered.
    #[serde(with = "date_str")]
    pub from: Date,
    /// The last day covered.
    #[serde(with = "date_str")]
    pub to: Date,
    /// For usage: the billable quantity.
    pub quantity: Option<Quantity>,
    /// Why.
    pub trace: Trace,
    /// Why, in one German sentence.
    pub explanation: String,
}

/// The result of [`rate()`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rated {
    /// The charges, in a deterministic order.
    pub charges: Vec<Charge>,
    /// The state to pass to the next batch of the same period.
    pub state: PeriodState,
}

struct Segment {
    from: Date,
    to: Date,
    rate: Decimal,
}

fn overflow() -> Refusal {
    Refusal::new(
        codes::RATE_OVERFLOW,
        "an amount or quantity is out of range",
    )
}

fn days_between(from: Date, to: Date) -> u32 {
    u32::try_from((to - from).whole_days() + 1).unwrap_or(0)
}

fn segments(tax: &TaxSchedule, from: Date, to: Date) -> Result<Vec<Segment>, Refusal> {
    let mut starts = vec![from];
    starts.extend(tax.changes_within(from, to));
    let mut out = Vec::new();
    for (i, start) in starts.iter().enumerate() {
        let end = match starts.get(i + 1) {
            Some(next) => next.previous_day().unwrap_or(*next),
            None => to,
        };
        let rate = tax.rate_on(*start).ok_or_else(|| {
            Refusal::new(
                codes::RATE_NO_TAX_RATE,
                format!("no tax rate is valid on {}", iso(*start)),
            )
            .fix("add a rate whose `from` is on or before that date")
        })?;
        out.push(Segment {
            from: *start,
            to: end,
            rate,
        });
    }
    Ok(out)
}

struct Ctx<'a> {
    book: &'a PriceBook,
    plan: &'a Plan,
    plan_id: &'a str,
    sub: &'a Subscription,
    period: Period,
    tax: &'a TaxSchedule,
}

impl Ctx<'_> {
    fn trace(&self, rule: String) -> Trace {
        Trace {
            rule,
            book_version: self.book.version().to_owned(),
            book_hash: self.book.hash().to_owned(),
            days: None,
            units_raw: None,
            units_rounded: None,
            allowance: None,
            tier: None,
            usage: Vec::new(),
            call_shares: trace::CallShares::default(),
            discount_month: None,
        }
    }
}

/// Rates one subscription for the period named by `state`.
///
/// On the first call for a period (a fresh [`PeriodState`]) it emits the period's
/// recurring charges (billed in advance, prorated by calendar day, split at VAT
/// changes), its one-off charges and its discounts, then the usage. Later calls with the
/// returned state rate usage only. Within a call, usage is processed in (date, id)
/// order; successive calls must be chronological.
///
/// The function is pure: equal inputs give byte-identical output.
///
/// ```
/// use telco_core::{Period, PeriodState, Subscription, UsageRecord, compile, rate};
///
/// let book = compile(&[(
///     "book.toml".to_owned(),
///     br#"
/// [book]
/// id = "demo"
/// version = "2026-11"
/// prices = "gross"
/// currency = "EUR"
///
/// [tax.standard]
/// rates = [{ from = "2021-01-01", percent = "19" }]
///
/// [kind.calls-mobile]
/// label = "Anrufe in Mobilfunknetze"
/// measure = "seconds"
///
/// [plan.fibre]
/// name = "Glasfaser 1000"
/// tax = "standard"
/// recurring.base = { label = "Glasfaser 1000", amount = "49.99" }
/// usage.calls-mobile = { label = "Anrufe in Mobilfunknetze", price = "0.19", per = "1 min", round = "60/60" }
/// "#
///     .to_vec(),
/// )])?;
///
/// let sub = Subscription { window: None, plan: "fibre".into(), start: time::macros::date!(2026 - 10 - 01), end: None };
/// let usage = [UsageRecord { id: "c1".into(), kind: "calls-mobile".into(), date: time::macros::date!(2026 - 11 - 12), quantity: 754 }];
/// let rated = rate(&book, &sub, &PeriodState::new("2026-11".parse()?), &usage)?;
///
/// assert_eq!(rated.charges.len(), 2);
/// assert_eq!(rated.charges[1].amount.to_string(), "2.47"); // 13 started minutes × 0.19
/// assert!(rated.charges[1].explanation.contains("60/60-Takt"));
/// # Ok::<(), telco_core::Refusal>(())
/// ```
#[allow(clippy::too_many_lines)]
pub fn rate(
    book: &PriceBook,
    sub: &Subscription,
    state: &PeriodState,
    usage: &[UsageRecord],
) -> Result<Rated, Refusal> {
    let plan = book.plan(&sub.plan).ok_or_else(|| {
        Refusal::new(
            codes::RATE_UNKNOWN_PLAN,
            format!("plan „{}“ is not in book {}", sub.plan, book.id()),
        )
    })?;
    if let Some(end) = sub.end
        && end < sub.start
    {
        return Err(Refusal::new(
            codes::RATE_INVALID_SUBSCRIPTION,
            format!(
                "the contract ends ({}) before it starts ({})",
                iso(end),
                iso(sub.start)
            ),
        ));
    }
    let tax = book.tax(&plan.tax).ok_or_else(|| {
        Refusal::new(
            codes::RATE_NO_TAX_RATE,
            format!("tax schedule „{}“ is missing", plan.tax),
        )
    })?;
    let period = state.period;
    let ctx = Ctx {
        book,
        plan,
        plan_id: &sub.plan,
        sub,
        period,
        tax,
    };

    let active = {
        let mut from = sub.start.max(period.first_day());
        let mut to = sub
            .end
            .map_or(period.last_day(), |e| e.min(period.last_day()));
        if let Some(w) = sub.window {
            from = from.max(w.from);
            to = to.min(w.to);
        }
        (from <= to).then_some((from, to))
    };

    // Validate usage before anything is computed.
    let mut seen = BTreeSet::new();
    for u in usage {
        if u.id.is_empty() {
            return Err(Refusal::new(
                codes::RATE_EMPTY_ID,
                "a usage record has no id",
            ));
        }
        if !seen.insert(u.id.as_str()) {
            return Err(Refusal::new(
                codes::RATE_DUPLICATE_USAGE,
                format!("usage id „{}“ appears twice", u.id),
            )
            .at(u.id.clone()));
        }
        if book.kind(&u.kind).is_none() {
            return Err(Refusal::new(
                codes::RATE_UNKNOWN_KIND,
                format!("usage kind „{}“ is not defined in the book", u.kind),
            )
            .at(u.id.clone()));
        }
        let inside = active.is_some_and(|(f, t)| u.date >= f && u.date <= t);
        if !inside {
            return Err(Refusal::new(
                codes::RATE_OUTSIDE_PERIOD,
                format!(
                    "usage dated {} is outside period {} or the contract",
                    iso(u.date),
                    period
                ),
            )
            .at(u.id.clone()));
        }
        if !plan.included.contains(&u.kind) && plan.usage_for(&u.kind).is_none() {
            return Err(Refusal::new(
                codes::RATE_UNPRICED_KIND,
                format!(
                    "plan „{}“ neither prices nor includes „{}“",
                    sub.plan, u.kind
                ),
            )
            .at(u.id.clone())
            .fix("add a usage charge or list the kind under `included`"));
        }
    }
    let mut sorted: Vec<&UsageRecord> = usage.iter().collect();
    sorted.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
    if let (Some(last), Some(first)) = (&state.last, sorted.first())
        && (first.date, &first.id) <= (last.date, &last.id)
    {
        return Err(Refusal::new(
            codes::RATE_OUT_OF_ORDER,
            "this batch is not later than the previous batch of the period",
        )
        .at(first.id.clone())
        .fix("rate batches in chronological order, or rate the period afresh"));
    }

    let mut out = state.clone();
    let mut charges = Vec::new();
    let segs = match active {
        Some((f, t)) => segments(tax, f, t)?,
        None => Vec::new(),
    };

    if !state.fixed_emitted {
        if let Some(range) = active {
            fixed_charges(&ctx, &segs, range, &mut charges)?;
        }
        out.fixed_emitted = true;
    }

    usage_charges(&ctx, &segs, &sorted, &mut out, &mut charges)?;

    if let Some(last) = sorted.last() {
        out.last = Some(UsageKey {
            date: last.date,
            id: last.id.clone(),
        });
    }
    Ok(Rated {
        charges,
        state: out,
    })
}

#[allow(clippy::too_many_lines)]
fn fixed_charges(
    ctx: &Ctx<'_>,
    segs: &[Segment],
    (active_from, active_to): (Date, Date),
    charges: &mut Vec<Charge>,
) -> Result<(), Refusal> {
    let month_days = u32::from(ctx.period.days());
    let version = ctx.book.version();
    let mut recurring_by_seg: BTreeMap<(String, Date), Decimal> = BTreeMap::new();

    for (item, r) in &ctx.plan.recurring {
        for s in segs {
            let days = days_between(s.from, s.to);
            let amount = r
                .amount
                .checked_mul(Decimal::from(days))
                .and_then(|x| x.checked_div(Decimal::from(month_days)))
                .ok_or_else(overflow)?;
            let d = Days {
                active: days,
                of: month_days,
            };
            let mut t = ctx.trace(format!("plan.{}.recurring.{item}", ctx.plan_id));
            t.days = Some(d);
            recurring_by_seg.insert((item.clone(), s.from), amount);
            charges.push(Charge {
                id: format!("recurring:{item}:{}", iso(s.from)),
                kind: ChargeKind::Recurring,
                item: item.clone(),
                label: r.label.clone(),
                amount,
                tax: ctx.plan.tax.clone(),
                rate: s.rate,
                from: s.from,
                to: s.to,
                quantity: None,
                explanation: trace::recurring(
                    &r.label,
                    r.amount,
                    d,
                    s.from,
                    s.to,
                    &ctx.period.german(),
                    version,
                ),
                trace: t,
            });
        }
    }

    for (item, o) in &ctx.plan.one_off {
        let date = match o.on {
            OneOffOn::Start => Some(ctx.sub.start),
            OneOffOn::End => ctx.sub.end,
        };
        let Some(date) = date else { continue };
        // Inside the billed days only, so a month split into windows bills it once.
        if date < active_from || date > active_to {
            continue;
        }
        let rate = ctx.tax.rate_on(date).ok_or_else(|| {
            Refusal::new(
                codes::RATE_NO_TAX_RATE,
                format!("no tax rate on {}", iso(date)),
            )
        })?;
        charges.push(Charge {
            id: format!("one-off:{item}"),
            kind: ChargeKind::OneOff,
            item: item.clone(),
            label: o.label.clone(),
            amount: o.amount,
            tax: ctx.plan.tax.clone(),
            rate,
            from: date,
            to: date,
            quantity: None,
            explanation: trace::one_off(&o.label, o.on == OneOffOn::Start, date, version),
            trace: ctx.trace(format!("plan.{}.one-off.{item}", ctx.plan_id)),
        });
    }

    let n = ctx.period.month_number_since(ctx.sub.start);
    for (item, d) in &ctx.plan.discounts {
        if n < 1 || n > i64::from(d.months) {
            continue;
        }
        let month = MonthOf {
            n: u16::try_from(n).unwrap_or(u16::MAX),
            of: d.months,
        };
        for s in segs {
            let base: Decimal = recurring_by_seg
                .iter()
                .filter(|((it, from), _)| {
                    *from == s.from
                        && match &d.scope {
                            DiscountScope::Recurring => true,
                            DiscountScope::Item(i) => i == it,
                        }
                })
                .map(|(_, a)| *a)
                .sum();
            if base.is_zero() {
                continue;
            }
            let days = days_between(s.from, s.to);
            let amount = match &d.value {
                DiscountValue::Amount(v) => {
                    let prorated = v
                        .checked_mul(Decimal::from(days))
                        .and_then(|x| x.checked_div(Decimal::from(month_days)))
                        .ok_or_else(overflow)?;
                    prorated.max(-base)
                }
                DiscountValue::Percent(p) => -(base * *p / Decimal::ONE_HUNDRED),
            };
            let scope = match &d.scope {
                DiscountScope::Recurring => "alle monatlichen Preise".to_owned(),
                DiscountScope::Item(i) => ctx
                    .plan
                    .recurring
                    .get(i)
                    .map_or_else(|| i.clone(), |r| format!("„{}“", r.label)),
            };
            let dd = Days {
                active: days,
                of: month_days,
            };
            let mut t = ctx.trace(format!("plan.{}.discount.{item}", ctx.plan_id));
            t.days = Some(dd);
            t.discount_month = Some(month);
            charges.push(Charge {
                id: format!("discount:{item}:{}", iso(s.from)),
                kind: ChargeKind::Discount,
                item: item.clone(),
                label: format!("{} (Monat {} von {})", d.label, month.n, month.of),
                amount,
                tax: ctx.plan.tax.clone(),
                rate: s.rate,
                from: s.from,
                to: s.to,
                quantity: None,
                explanation: trace::discount(&d.label, month, &scope, dd, ctx.book.version()),
                trace: t,
            });
        }
    }
    Ok(())
}

#[derive(Default)]
struct Acc {
    to: Option<Date>,
    rate: Decimal,
    raw: u64,
    rounded: u64,
    drawn: u64,
    billable: u64,
    #[cfg(feature = "itemisation")]
    calls: Vec<crate::trace::CallShare>,
    usage: Vec<String>,
}

#[allow(clippy::too_many_lines)]
fn usage_charges(
    ctx: &Ctx<'_>,
    segs: &[Segment],
    sorted: &[&UsageRecord],
    out: &mut PeriodState,
    charges: &mut Vec<Charge>,
) -> Result<(), Refusal> {
    let mut priced: BTreeMap<(String, usize, Date), Acc> = BTreeMap::new();
    let mut included: BTreeMap<(String, Date), Acc> = BTreeMap::new();

    for u in sorted {
        let seg = segs
            .iter()
            .find(|s| u.date >= s.from && u.date <= s.to)
            .ok_or_else(|| {
                Refusal::new(codes::RATE_OUTSIDE_PERIOD, "usage outside the contract")
                    .at(u.id.clone())
            })?;
        if ctx.plan.included.contains(&u.kind) {
            let a = included.entry((u.kind.clone(), seg.from)).or_default();
            a.to = Some(seg.to);
            a.rate = seg.rate;
            a.raw = a.raw.checked_add(u.quantity).ok_or_else(overflow)?;
            a.usage.push(u.id.clone());
            continue;
        }
        let Some((item, charge)) = ctx.plan.usage_for(&u.kind) else {
            continue;
        };
        let rounded = charge.round.apply(u.quantity).ok_or_else(overflow)?;
        let mut drawn = 0;
        if let Some((aid, al)) = ctx.plan.allowance_for(&u.kind) {
            let used = out.allowance_used.entry(aid.to_owned()).or_insert(0);
            drawn = rounded.min(al.units.saturating_sub(*used));
            *used += drawn;
        }
        let billable = rounded - drawn;

        let mut c = out.cumulative.get(item).copied().unwrap_or(0);
        let tier_of = |c: u64| {
            charge
                .tiers
                .iter()
                .position(|t| t.up_to.is_none_or(|u| c < u))
                .unwrap_or(charge.tiers.len() - 1)
        };
        let home = tier_of(c);
        {
            let a = priced.entry((item.to_owned(), home, seg.from)).or_default();
            a.to = Some(seg.to);
            a.rate = seg.rate;
            a.raw = a.raw.checked_add(u.quantity).ok_or_else(overflow)?;
            a.rounded = a.rounded.checked_add(rounded).ok_or_else(overflow)?;
            a.drawn = a.drawn.checked_add(drawn).ok_or_else(overflow)?;
            a.usage.push(u.id.clone());
            #[cfg(feature = "itemisation")]
            if billable == 0 && charge.measure == Measure::Seconds {
                a.calls.push(trace::CallShare {
                    id: u.id.clone(),
                    units: 0,
                    amount: Decimal::ZERO,
                });
            }
        }
        let mut remaining = billable;
        while remaining > 0 {
            let i = tier_of(c);
            let room = charge.tiers[i].up_to.map_or(remaining, |up| up - c);
            let take = remaining.min(room);
            let a = priced.entry((item.to_owned(), i, seg.from)).or_default();
            a.to = Some(seg.to);
            a.rate = seg.rate;
            let before = a.billable;
            a.billable = before.checked_add(take).ok_or_else(overflow)?;
            #[cfg(feature = "itemisation")]
            if charge.measure == Measure::Seconds {
                let at = |units: u64| {
                    charge.tiers[i]
                        .price
                        .checked_mul(Decimal::from(units))
                        .and_then(|value| value.checked_div(Decimal::from(charge.per)))
                        .map(crate::money::round_line)
                        .ok_or_else(overflow)
                };
                a.calls.push(crate::trace::CallShare {
                    id: u.id.clone(),
                    units: take,
                    amount: at(a.billable)? - at(before)?,
                });
            }
            c = c.checked_add(take).ok_or_else(overflow)?;
            remaining -= take;
        }
        out.cumulative.insert(item.to_owned(), c);
    }

    for ((item, tier, from), a) in priced {
        let Some(charge) = ctx.plan.usage.get(&item) else {
            continue;
        };
        let price = charge.tiers[tier].price;
        let amount = price
            .checked_mul(Decimal::from(a.billable))
            .and_then(|x| x.checked_div(Decimal::from(charge.per)))
            .ok_or_else(overflow)?;
        let allowance = ctx
            .plan
            .allowances
            .iter()
            .find(|(_, al)| al.kinds.iter().any(|k| charge.kinds.contains(k)));
        let mut t = ctx.trace(format!("plan.{}.usage.{item}", ctx.plan_id));
        t.units_raw = Some(a.raw);
        t.units_rounded = Some(a.rounded);
        t.allowance = allowance
            .filter(|_| a.drawn > 0)
            .map(|(aid, _)| AllowanceDraw {
                item: aid.clone(),
                units: a.drawn,
            });
        let multi = charge.tiers.len() > 1;
        t.tier = multi.then_some(tier);
        t.usage.clone_from(&a.usage);
        #[cfg(feature = "itemisation")]
        {
            t.call_shares.entries = a.calls;
        }
        let tier_suffix = if multi {
            format!(" – Stufe {}", tier + 1)
        } else {
            String::new()
        };
        charges.push(Charge {
            id: format!("usage:{item}:{tier:02}:{}", iso(from)),
            kind: ChargeKind::Usage,
            item: item.clone(),
            label: format!("{}{tier_suffix}", charge.label),
            amount,
            tax: ctx.plan.tax.clone(),
            rate: a.rate,
            from,
            to: a.to.unwrap_or(from),
            quantity: Some(crate::rate::Quantity {
                units: a.billable,
                measure: charge.measure,
            }),
            explanation: trace::usage(
                &charge.label,
                a.usage.len(),
                charge.measure,
                a.raw,
                a.rounded,
                charge.round,
                allowance.map(|(_, al)| (al.label.as_str(), a.drawn)),
                a.billable,
                price,
                charge.per,
                t.tier,
                ctx.book.version(),
            ),
            trace: t,
        });
    }

    for ((kind, from), a) in included {
        let k = ctx.book.kind(&kind);
        let (label, measure) = k.map_or((kind.clone(), Measure::Count), |k| {
            (k.label.clone(), k.measure)
        });
        let mut t = ctx.trace(format!("plan.{}.included", ctx.plan_id));
        t.units_raw = Some(a.raw);
        t.usage.clone_from(&a.usage);
        charges.push(Charge {
            id: format!("included:{kind}:{}", iso(from)),
            kind: ChargeKind::Included,
            item: kind.clone(),
            label: label.clone(),
            amount: Decimal::ZERO,
            tax: ctx.plan.tax.clone(),
            rate: a.rate,
            from,
            to: a.to.unwrap_or(from),
            quantity: Some(Quantity {
                units: a.raw,
                measure,
            }),
            explanation: trace::included(&label, a.usage.len(), measure, a.raw),
            trace: t,
        });
    }
    Ok(())
}
