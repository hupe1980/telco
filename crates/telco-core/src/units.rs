//! Measures, quantities and unit rounding (the Takt).

use std::fmt;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// What a usage kind counts.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Measure {
    /// Duration in whole seconds (voice).
    Seconds,
    /// Volume in bytes (data).
    Bytes,
    /// A count of events (SMS, API calls).
    Count,
}

impl Measure {
    /// The German word for one unit of this measure in a sentence.
    pub fn unit_word(self) -> &'static str {
        match self {
            Self::Seconds => "Sekunden",
            Self::Bytes => "Byte",
            Self::Count => "Stück",
        }
    }
}

const SECONDS: &[(&str, u64)] = &[("s", 1), ("sec", 1), ("min", 60), ("h", 3_600)];
const BYTES: &[(&str, u64)] = &[
    ("B", 1),
    ("KB", 1_000),
    ("MB", 1_000_000),
    ("GB", 1_000_000_000),
    ("TB", 1_000_000_000_000),
    ("KiB", 1 << 10),
    ("MiB", 1 << 20),
    ("GiB", 1 << 30),
    ("TiB", 1 << 40),
];

/// Parses a quantity in `measure`: `"60 s"`, `"1 min"`, `"25 GB"`, `"1.5 GB"`, `"3"`.
///
/// The result must be a whole number of base units (seconds, bytes, events).
///
/// ```
/// use telco_core::units::{Measure, parse_quantity};
///
/// assert_eq!(parse_quantity("1 min", Measure::Seconds), Ok(60));
/// assert_eq!(parse_quantity("1.5 GB", Measure::Bytes), Ok(1_500_000_000));
/// assert_eq!(parse_quantity("1 KiB", Measure::Bytes), Ok(1_024));
/// assert!(parse_quantity("1 GB", Measure::Seconds).is_err());
/// ```
pub fn parse_quantity(s: &str, measure: Measure) -> Result<u64, String> {
    let mut parts = s.split_whitespace();
    let number = parts.next().ok_or_else(|| "an empty quantity".to_owned())?;
    let unit = parts.next();
    if parts.next().is_some() {
        return Err(format!("„{s}“ has more than a number and a unit"));
    }
    let factor = match (measure, unit) {
        (Measure::Count, None) => 1,
        (Measure::Count, Some(u)) => return Err(format!("a count takes no unit, found „{u}“")),
        (Measure::Seconds | Measure::Bytes, None) => {
            return Err(format!("„{s}“ needs a unit"));
        }
        (Measure::Seconds, Some(u)) => lookup(SECONDS, u)?,
        (Measure::Bytes, Some(u)) => lookup(BYTES, u)?,
    };
    if number.contains(['e', 'E']) {
        return Err(format!("„{number}“ uses an exponent; write the digits"));
    }
    let n = Decimal::from_str_exact(number).map_err(|_| format!("„{number}“ is not a number"))?;
    if n.is_sign_negative() {
        return Err(format!("„{s}“ is negative"));
    }
    let base = n
        .checked_mul(Decimal::from(factor))
        .ok_or_else(|| format!("„{s}“ is too large"))?;
    if !base.fract().is_zero() {
        return Err(format!("„{s}“ is not a whole number of base units"));
    }
    u64::try_from(base).map_err(|_| format!("„{s}“ is too large"))
}

fn lookup(table: &[(&str, u64)], unit: &str) -> Result<u64, String> {
    table
        .iter()
        .find(|(u, _)| *u == unit)
        .map(|(_, f)| *f)
        .ok_or_else(|| {
            let known: Vec<&str> = table.iter().map(|(u, _)| *u).collect();
            format!("unknown unit „{unit}“ (known: {})", known.join(", "))
        })
}

/// How a single event's quantity is rounded before it is priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum UnitRounding {
    /// No rounding.
    None,
    /// Voice Takt `first/step`: at least `first` seconds, then whole `step`s.
    Takt {
        /// The minimum charged seconds of a non-zero call.
        first: u64,
        /// The step after the minimum.
        step: u64,
    },
    /// Round up to a multiple of `step` base units (data).
    Step {
        /// The step in base units.
        step: u64,
    },
}

impl UnitRounding {
    /// Parses `"60/60"`, `"60/1"`, `"1/1"` (seconds), a quantity such as `"1 KB"`
    /// (bytes) or `"none"`.
    pub fn parse(s: &str, measure: Measure) -> Result<Self, String> {
        if s == "none" {
            return Ok(Self::None);
        }
        match measure {
            Measure::Seconds => {
                let (a, b) = s
                    .split_once('/')
                    .ok_or_else(|| format!("„{s}“ is not a Takt; write first/step, e.g. 60/60"))?;
                let first: u64 = a
                    .trim()
                    .parse()
                    .map_err(|_| format!("„{a}“ is not a number"))?;
                let step: u64 = b
                    .trim()
                    .parse()
                    .map_err(|_| format!("„{b}“ is not a number"))?;
                if step == 0 || first < step {
                    return Err(format!("Takt „{s}“ needs first ≥ step ≥ 1"));
                }
                Ok(Self::Takt { first, step })
            }
            Measure::Bytes => {
                let step = parse_quantity(s, Measure::Bytes)?;
                if step == 0 {
                    return Err("a zero step".to_owned());
                }
                Ok(Self::Step { step })
            }
            Measure::Count => Err(format!("counts are not rounded; write \"none\", not „{s}“")),
        }
    }

    /// Rounds one event's quantity. A zero quantity stays zero. `None` on overflow.
    pub fn apply(self, quantity: u64) -> Option<u64> {
        if quantity == 0 {
            return Some(0);
        }
        match self {
            Self::None => Some(quantity),
            Self::Takt { first, step } => {
                if quantity <= first {
                    Some(first)
                } else {
                    let rest = quantity - first;
                    let steps = rest.div_ceil(step);
                    first.checked_add(steps.checked_mul(step)?)
                }
            }
            Self::Step { step } => quantity.div_ceil(step).checked_mul(step),
        }
    }
}

impl fmt::Display for UnitRounding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("ohne Rundung"),
            Self::Takt { first, step } => write!(f, "im {first}/{step}-Takt"),
            Self::Step { step } => write!(f, "in {}-Schritten", human(*step, Measure::Bytes)),
        }
    }
}

/// A quantity for people, in German: `13 Min.`, `12:34 Min.`, `1,5 GB`, `3 Stück`.
///
/// ```
/// use telco_core::units::{Measure, human};
///
/// assert_eq!(human(780, Measure::Seconds), "13 Min.");
/// assert_eq!(human(754, Measure::Seconds), "12:34 Min.");
/// assert_eq!(human(1_500_000_000, Measure::Bytes), "1,5 GB");
/// assert_eq!(human(3, Measure::Count), "3 Stück");
/// ```
pub fn human(quantity: u64, measure: Measure) -> String {
    match measure {
        Measure::Seconds => {
            if quantity.is_multiple_of(60) {
                format!("{} Min.", quantity / 60)
            } else {
                format!("{}:{:02} Min.", quantity / 60, quantity % 60)
            }
        }
        Measure::Bytes => {
            let (unit, factor) = [
                ("TB", 1_000_000_000_000_u64),
                ("GB", 1_000_000_000),
                ("MB", 1_000_000),
                ("KB", 1_000),
            ]
            .into_iter()
            .find(|(_, f)| quantity >= *f)
            .unwrap_or(("B", 1));
            let value = (Decimal::from(quantity) / Decimal::from(factor))
                .round_dp(3)
                .normalize();
            format!("{} {unit}", value.to_string().replace('.', ","))
        }
        Measure::Count => format!("{quantity} Stück"),
    }
}
