//! The one source of "today": the Europe/Berlin date of the system clock, or a test
//! clock. Every pass and query takes its business date from here, never from SQL.

use std::sync::RwLock;

use time::{Date, Month};

/// Supplies the business date.
pub trait Clock: Send + Sync {
    /// Today's Europe/Berlin date.
    fn today(&self) -> Date;
    /// Trusted receipt time for actions captured by this service.
    fn instant(&self) -> time::OffsetDateTime;
    /// Sets the date; only a test clock accepts this.
    fn set(&self, _today: Date) -> bool {
        false
    }
    /// Whether this is a test clock.
    fn is_test(&self) -> bool {
        false
    }
}

/// The system clock in Europe/Berlin.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn instant(&self) -> time::OffsetDateTime {
        time::OffsetDateTime::now_utc()
    }

    fn today(&self) -> Date {
        let now = jiff::Timestamp::now()
            .in_tz("Europe/Berlin")
            .unwrap_or_else(|_| jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::UTC));
        let d = now.date();
        Month::try_from(u8::try_from(d.month()).unwrap_or(1))
            .ok()
            .and_then(|m| {
                Date::from_calendar_date(i32::from(d.year()), m, u8::try_from(d.day()).unwrap_or(1))
                    .ok()
            })
            .unwrap_or(Date::MIN)
    }
}

/// A clock tests and demos set by hand.
#[derive(Debug)]
pub struct TestClock {
    today: RwLock<Date>,
}

impl TestClock {
    /// A test clock at `today`.
    pub fn new(today: Date) -> Self {
        Self {
            today: RwLock::new(today),
        }
    }
}

impl Clock for TestClock {
    fn instant(&self) -> time::OffsetDateTime {
        // Noon UTC falls on the selected Berlin date in both summer and winter.
        self.today()
            .with_time(time::macros::time!(12:00))
            .assume_utc()
    }

    fn today(&self) -> Date {
        *self
            .today
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn set(&self, today: Date) -> bool {
        *self
            .today
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = today;
        true
    }

    fn is_test(&self) -> bool {
        true
    }
}

/// The wall clock in Unix seconds, for transport only (a webhook timestamp), never a
/// business date. This module is the one place that reads the system time.
pub fn unix_seconds() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// The wall clock as an instant, for transport only (a delivery's next attempt).
pub fn wall_time() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc()
}
