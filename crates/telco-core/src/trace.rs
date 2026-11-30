//! [`Trace`]: why a charge is what it is, and the German sentence that says so.

use std::fmt::Write as _;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::money::{eur, eur_price};
use crate::period::german;
use crate::units::{Measure, UnitRounding, human};

/// Optional per-call evidence for invoice sealing. The default rater keeps no call shares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallShares {
    /// The share from each participating call in rating order.
    #[cfg(feature = "itemisation")]
    pub entries: Vec<CallShare>,
}

/// The billable seconds and marginal line cents assigned to one call.
#[cfg(feature = "itemisation")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallShare {
    /// Opaque usage identifier.
    pub id: String,
    /// Seconds remaining after rounding and allowances in this tier.
    pub units: u64,
    /// Difference between rounded cumulative line amounts before and after the call.
    pub amount: Decimal,
}

/// The evidence behind one charge.
///
/// It names the rule and price-book version that priced it, the units before and after
/// rounding, the allowance it drew and the usage records it consumed — by id, kind and
/// class only, never by destination number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    /// The price-book path of the priced item, e.g. `plan.glasfaser-1000.recurring.base`.
    pub rule: String,
    /// The book's version label.
    pub book_version: String,
    /// The book's content hash.
    pub book_hash: String,
    /// Days charged and days in the month, for prorated charges.
    pub days: Option<Days>,
    /// Units as measured, summed over the usage records.
    pub units_raw: Option<u64>,
    /// Units after each record's rounding, summed.
    pub units_rounded: Option<u64>,
    /// Units drawn from an allowance.
    pub allowance: Option<AllowanceDraw>,
    /// The tier (0-based) the units were priced in.
    pub tier: Option<usize>,
    /// The usage record ids this charge consumed, in rating order.
    pub usage: Vec<String>,
    /// Itemisation input for the sealing transaction. Kept outside published bill traces.
    #[serde(skip)]
    pub call_shares: CallShares,
    /// For discounts: month `n` of `of`.
    pub discount_month: Option<MonthOf>,
}

/// Days charged out of the month's days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Days {
    /// Days charged.
    pub active: u32,
    /// Days in the month.
    pub of: u32,
}

/// Units drawn from an allowance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowanceDraw {
    /// The allowance id.
    pub item: String,
    /// Units drawn.
    pub units: u64,
}

/// Month `n` of `of`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthOf {
    /// This month's number, starting at 1 with the contract start month.
    pub n: u16,
    /// The discount's duration in months.
    pub of: u16,
}

pub(crate) fn recurring(
    label: &str,
    monthly: Decimal,
    days: Days,
    from: time::Date,
    to: time::Date,
    month: &str,
    version: &str,
) -> String {
    if days.active == days.of {
        format!(
            "Monatspreis „{label}“ für {month}: {}. Preisbuch {version}.",
            eur(monthly)
        )
    } else {
        format!(
            "„{label}“ anteilig für {} von {} Tagen ({}–{}) bei einem Monatspreis von {}. Preisbuch {version}.",
            days.active,
            days.of,
            german(from),
            german(to),
            eur(monthly)
        )
    }
}

pub(crate) fn one_off(label: &str, on_start: bool, date: time::Date, version: &str) -> String {
    let when = if on_start {
        "zum Vertragsbeginn"
    } else {
        "zum Vertragsende"
    };
    format!(
        "Einmalig „{label}“ {when} am {}. Preisbuch {version}.",
        german(date)
    )
}

pub(crate) fn discount(
    label: &str,
    month: MonthOf,
    scope: &str,
    days: Days,
    version: &str,
) -> String {
    let part = if days.active == days.of {
        String::new()
    } else {
        format!(", anteilig für {} von {} Tagen", days.active, days.of)
    };
    format!(
        "„{label}“ im {}. von {} Monaten ab Vertragsbeginn auf {scope}{part}. Preisbuch {version}.",
        month.n, month.of
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn usage(
    label: &str,
    records: usize,
    measure: Measure,
    raw: u64,
    rounded: u64,
    rounding: UnitRounding,
    drawn: Option<(&str, u64)>,
    billable: u64,
    price: Decimal,
    per: u64,
    tier: Option<usize>,
    version: &str,
) -> String {
    let what = if records == 1 {
        "1 Vorgang".to_owned()
    } else {
        format!("{records} Vorgänge")
    };
    let mut s = format!("„{label}“: {what}, gemessen {}", human_or_raw(raw, measure));
    if rounded != raw {
        let _ = write!(
            s,
            ", {rounding} gerundet auf {}",
            human_or_raw(rounded, measure)
        );
    }
    if let Some((allowance, units)) = drawn
        && units > 0
    {
        let _ = write!(
            s,
            ", davon {} aus „{allowance}“",
            human_or_raw(units, measure)
        );
    }
    let _ = write!(
        s,
        "; berechnet {} zu {} je {}",
        human_or_raw(billable, measure),
        eur_price(price),
        per_unit(per, measure)
    );
    if let Some(t) = tier {
        let _ = write!(s, " (Stufe {})", t + 1);
    }
    let _ = write!(s, ". Preisbuch {version}.");
    s
}

pub(crate) fn included(label: &str, records: usize, measure: Measure, raw: u64) -> String {
    let what = if records == 1 {
        "1 Vorgang".to_owned()
    } else {
        format!("{records} Vorgänge")
    };
    format!(
        "„{label}“: {what}, zusammen {}, sind im Tarif enthalten.",
        human_or_raw(raw, measure)
    )
}

/// „Minute", „GB", „Stück" for a price's reference quantity.
fn per_unit(per: u64, measure: Measure) -> String {
    let named = match (measure, per) {
        (Measure::Seconds, 1) => Some("Sekunde"),
        (Measure::Seconds, 60) => Some("Minute"),
        (Measure::Seconds, 3_600) => Some("Stunde"),
        (Measure::Bytes, 1_000) => Some("KB"),
        (Measure::Bytes, 1_000_000) => Some("MB"),
        (Measure::Bytes, 1_000_000_000) => Some("GB"),
        (Measure::Bytes, 1_000_000_000_000) => Some("TB"),
        (Measure::Count, 1) => Some("Stück"),
        _ => None,
    };
    named.map_or_else(|| human_or_raw(per, measure), str::to_owned)
}

fn human_or_raw(q: u64, measure: Measure) -> String {
    match measure {
        Measure::Seconds if q < 60 => format!("{q} Sekunden"),
        Measure::Bytes if q < 1_000 => format!("{q} Byte"),
        _ => human(q, measure),
    }
}
