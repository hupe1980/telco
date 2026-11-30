//! [`Period`]: the calendar month a bill covers, and date helpers.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::{Date, Month, macros::format_description};

use crate::refusal::{Refusal, codes};

/// A calendar month in Europe/Berlin, the billing period.
///
/// ```
/// use telco_core::Period;
///
/// let p: Period = "2026-02".parse()?;
/// assert_eq!(p.days(), 28);
/// assert_eq!(p.to_string(), "2026-02");
/// # Ok::<(), telco_core::Refusal>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Period {
    first: Date,
}

impl Period {
    /// The period for `year` and `month` (1–12).
    pub fn new(year: i32, month: u8) -> Result<Self, Refusal> {
        let m = Month::try_from(month).map_err(|_| {
            Refusal::new(
                codes::INPUT_INVALID,
                format!("{month} is not a month (1–12)"),
            )
        })?;
        let first = Date::from_calendar_date(year, m, 1).map_err(|_| {
            Refusal::new(
                codes::INPUT_INVALID,
                format!("{year}-{month:02} is out of range"),
            )
        })?;
        Ok(Self { first })
    }

    /// The period containing `date`.
    pub fn containing(date: Date) -> Self {
        Self {
            first: date.replace_day(1).unwrap_or(date),
        }
    }

    /// The first day of the month.
    pub fn first_day(self) -> Date {
        self.first
    }

    /// The last day of the month.
    pub fn last_day(self) -> Date {
        self.first.replace_day(self.days()).unwrap_or(self.first)
    }

    /// The number of days in the month (28–31).
    pub fn days(self) -> u8 {
        self.first.month().length(self.first.year())
    }

    /// The following month.
    #[must_use]
    pub fn next(self) -> Self {
        Self::containing(self.last_day().next_day().unwrap_or(self.first))
    }

    /// The preceding month.
    #[must_use]
    pub fn previous(self) -> Self {
        Self::containing(self.first.previous_day().unwrap_or(self.first))
    }

    /// The calendar year.
    pub fn year(self) -> i32 {
        self.first.year()
    }

    /// The calendar month, 1–12.
    pub fn month(self) -> u8 {
        u8::from(self.first.month())
    }

    /// Whether `date` falls in this month.
    pub fn contains(self, date: Date) -> bool {
        date >= self.first && date <= self.last_day()
    }

    /// How many months `self` is after the month containing `start`, counting that
    /// month as month 1.
    pub fn month_number_since(self, start: Date) -> i64 {
        let a = i64::from(start.year()) * 12 + i64::from(u8::from(start.month()));
        let b = i64::from(self.year()) * 12 + i64::from(self.month());
        b - a + 1
    }

    /// German month name and year: „November 2026".
    pub fn german(self) -> String {
        const NAMES: [&str; 12] = [
            "Januar",
            "Februar",
            "März",
            "April",
            "Mai",
            "Juni",
            "Juli",
            "August",
            "September",
            "Oktober",
            "November",
            "Dezember",
        ];
        format!("{} {}", NAMES[usize::from(self.month() - 1)], self.year())
    }
}

impl fmt::Display for Period {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}", self.year(), self.month())
    }
}

impl FromStr for Period {
    type Err = Refusal;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || {
            Refusal::new(codes::INPUT_INVALID, format!("„{s}“ is not a period"))
                .fix("write the month as YYYY-MM, for example 2026-11")
        };
        let (y, m) = s.split_once('-').ok_or_else(bad)?;
        if y.len() != 4 || m.len() != 2 || !y.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        let y: i32 = y.parse().map_err(|_| bad())?;
        let m: u8 = m.parse().map_err(|_| bad())?;
        Self::new(y, m).map_err(|_| bad())
    }
}

impl Serialize for Period {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Period {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse()
            .map_err(|e: Refusal| serde::de::Error::custom(e.message))
    }
}

/// Parses an ISO date `YYYY-MM-DD`.
pub fn parse_date(s: &str) -> Result<Date, Refusal> {
    Date::parse(s, format_description!("[year]-[month]-[day]")).map_err(|_| {
        Refusal::new(codes::INPUT_INVALID, format!("„{s}“ is not a date"))
            .fix("write the date as YYYY-MM-DD")
    })
}

/// ISO form `YYYY-MM-DD`.
pub fn iso(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

/// German form `DD.MM.YYYY`.
pub fn german(date: Date) -> String {
    format!(
        "{:02}.{:02}.{:04}",
        date.day(),
        u8::from(date.month()),
        date.year()
    )
}

/// Serde as `YYYY-MM-DD`.
pub mod date_str {
    use serde::{Deserialize, Deserializer, Serializer};
    use time::Date;

    /// Serializes a date as `YYYY-MM-DD`.
    pub fn serialize<S: Serializer>(d: &Date, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&super::iso(*d))
    }

    /// Deserializes a date from `YYYY-MM-DD`.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Date, D::Error> {
        let s = String::deserialize(d)?;
        super::parse_date(&s).map_err(|e| serde::de::Error::custom(e.message))
    }
}

/// Serde for `Option<Date>` as `YYYY-MM-DD`.
pub mod opt_date_str {
    use serde::{Deserialize, Deserializer, Serializer};
    use time::Date;

    /// Serializes an optional date.
    pub fn serialize<S: Serializer>(d: &Option<Date>, s: S) -> Result<S::Ok, S::Error> {
        match d {
            Some(d) => s.collect_str(&super::iso(*d)),
            None => s.serialize_none(),
        }
    }

    /// Deserializes an optional date.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Date>, D::Error> {
        let s = Option::<String>::deserialize(d)?;
        s.map(|s| super::parse_date(&s).map_err(|e| serde::de::Error::custom(e.message)))
            .transpose()
    }
}
