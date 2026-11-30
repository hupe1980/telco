//! Contract law: terms, the dates German law derives from them, and the subscription
//! lifecycle.
//!
//! Every date here is computed, never typed in, and every result that depends on a law
//! names the rule that decided. The functions are pure: the receipt date and "today" are
//! parameters.
//!
//! ```
//! use telco_core::contract::{Basis, Terms, initial_term_end, last_day_to_cancel, termination};
//! use time::macros::date;
//!
//! let terms = Terms { consumer: true, start: date!(2026 - 10 - 01), initial_months: 24, notice_months: 1, renews: true };
//! assert_eq!(initial_term_end(&terms), Some(date!(2028 - 09 - 30)));
//! assert_eq!(last_day_to_cancel(&terms), Some(date!(2028 - 08 - 31)));
//!
//! // Too late for the initial term: the contract renews and ends one month after receipt.
//! let t = termination(&terms, date!(2028 - 09 - 10), None);
//! assert_eq!(t.effective, date!(2028 - 10 - 10));
//! assert_eq!(t.basis, Basis::RenewedOneMonth);
//! assert_eq!(t.rule, Some("DE-TKG-56-3-renewed"));
//! ```

use serde::{Deserialize, Serialize};
use time::{Date, Duration, Month};

use crate::period::{date_str, german};
use crate::refusal::{Refusal, codes};
use crate::rules;

/// The longest initial term a consumer contract may have (§ 56 Abs. 1 TKG).
pub const CONSUMER_MAX_INITIAL_MONTHS: u16 = 24;
/// The longest notice before the end of a consumer's initial term (§ 309 Nr. 9 lit. c BGB).
pub const CONSUMER_MAX_NOTICE_MONTHS: u16 = 1;
/// The notice after tacit renewal (§ 56 Abs. 3 TKG).
pub const RENEWED_NOTICE_MONTHS: u16 = 1;
/// Upper bounds the store accepts for any contract.
pub const MAX_INITIAL_MONTHS: u16 = 120;
/// Upper bound for a notice period.
pub const MAX_NOTICE_MONTHS: u16 = 24;

/// A contract's terms, as agreed at conclusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    /// Whether the customer is a consumer (§ 13 BGB).
    pub consumer: bool,
    /// The first day of the contract.
    #[serde(with = "date_str")]
    pub start: Date,
    /// The initial (minimum) term in months; 0 for a contract indefinite from the start.
    pub initial_months: u16,
    /// Notice before the end of the initial term in months (for an indefinite contract:
    /// the notice period).
    pub notice_months: u16,
    /// Whether the contract renews tacitly into an indefinite contract.
    pub renews: bool,
}

/// Validates terms: the consumer caps of § 56 Abs. 1 TKG and § 309 Nr. 9 BGB, and the
/// ranges the store accepts.
pub fn validate(terms: &Terms) -> Result<(), Refusal> {
    if terms.initial_months > MAX_INITIAL_MONTHS || terms.notice_months > MAX_NOTICE_MONTHS {
        return Err(Refusal::new(
            codes::CONTRACT_INVALID_TERMS,
            format!(
                "an initial term of {} months or a notice of {} months is out of range",
                terms.initial_months, terms.notice_months
            ),
        )
        .fix(format!(
            "use at most {MAX_INITIAL_MONTHS} months of term and {MAX_NOTICE_MONTHS} months of notice"
        )));
    }
    if terms.consumer && terms.initial_months > CONSUMER_MAX_INITIAL_MONTHS {
        return Err(Refusal::new(
            codes::CONTRACT_TERM_TOO_LONG,
            format!(
                "a consumer contract may bind for at most {CONSUMER_MAX_INITIAL_MONTHS} months, not {}",
                terms.initial_months
            ),
        )
        .rule(rules::TKG_56_1_TERM.id)
        .fix("offer at most 24 months"));
    }
    if terms.consumer && terms.notice_months > CONSUMER_MAX_NOTICE_MONTHS {
        return Err(Refusal::new(
            codes::CONTRACT_NOTICE_TOO_LONG,
            format!(
                "a consumer's notice before the end of the term may be at most one month, not {}",
                terms.notice_months
            ),
        )
        .rule(rules::BGB_309_9_C_NOTICE.id)
        .fix("set the notice to one month or less"));
    }
    if term_end(terms.start, terms.initial_months).is_none() && terms.initial_months > 0 {
        return Err(Refusal::new(
            codes::CONTRACT_INVALID_TERMS,
            "the term ends out of range",
        ));
    }
    Ok(())
}

fn shift_month(year: i32, month: Month, by: i32) -> Option<(i32, Month)> {
    let index = year.checked_mul(12)? + i32::from(u8::from(month)) - 1 + by;
    let y = index.div_euclid(12);
    let m = u8::try_from(index.rem_euclid(12) + 1).ok()?;
    Some((y, Month::try_from(m).ok()?))
}

/// The day numbered `day` in the month `by` months after `date`'s month, or `None` if
/// that month has no such day; with the month's last day.
fn corresponding(date: Date, by: i32, day: u8) -> Option<(Option<Date>, Date)> {
    let (y, m) = shift_month(date.year(), date.month(), by)?;
    let last = Date::from_calendar_date(y, m, m.length(y)).ok()?;
    Some((Date::from_calendar_date(y, m, day).ok(), last))
}

/// The end of a term of `months` months starting at the beginning of `start`
/// (§ 187 Abs. 2, § 188 Abs. 2 and 3 BGB): the day before the day of the same number,
/// or the last day of the month if that day does not exist.
///
/// ```
/// use telco_core::contract::term_end;
/// use time::macros::date;
///
/// assert_eq!(term_end(date!(2026 - 10 - 01), 24), Some(date!(2028 - 09 - 30)));
/// assert_eq!(term_end(date!(2027 - 01 - 31), 1), Some(date!(2027 - 02 - 28)));
/// ```
pub fn term_end(start: Date, months: u16) -> Option<Date> {
    if months == 0 {
        return None;
    }
    let (same, last) = corresponding(start, i32::from(months), start.day())?;
    match same {
        Some(d) => d.previous_day(),
        None => Some(last),
    }
}

/// The end of a period of `months` months after an event on `date` (§ 187 Abs. 1,
/// § 188 Abs. 2 and 3 BGB): the day of the same number, or the last day of the month.
///
/// ```
/// use telco_core::contract::after_event;
/// use time::macros::date;
///
/// assert_eq!(after_event(date!(2028 - 09 - 10), 1), Some(date!(2028 - 10 - 10)));
/// assert_eq!(after_event(date!(2029 - 01 - 31), 1), Some(date!(2029 - 02 - 28)));
/// ```
pub fn after_event(date: Date, months: u16) -> Option<Date> {
    if months == 0 {
        return Some(date);
    }
    let (same, last) = corresponding(date, i32::from(months), date.day())?;
    Some(same.unwrap_or(last))
}

/// The last day of the initial term, or `None` for a contract indefinite from the start.
pub fn initial_term_end(terms: &Terms) -> Option<Date> {
    term_end(terms.start, terms.initial_months)
}

/// The last day a termination may arrive to end the contract at the end of its initial
/// term: the latest receipt date whose notice period ends on or before that day.
pub fn last_day_to_cancel(terms: &Terms) -> Option<Date> {
    let end = initial_term_end(terms)?;
    let n = terms.notice_months;
    if n == 0 {
        return Some(end);
    }
    let (same, last) = corresponding(end, -i32::from(n), end.day())?;
    let mut day = same.unwrap_or(last);
    // Walk to the latest day whose period still ends in time (§ 188 Abs. 3 BGB makes
    // several receipt days end on the same last day of a short month).
    for _ in 0..4 {
        match day.next_day() {
            Some(next) if after_event(next, n).is_some_and(|e| e <= end) => day = next,
            _ => break,
        }
    }
    while after_event(day, n).is_none_or(|e| e > end) {
        day = day.previous_day()?;
    }
    Some(day)
}

/// The day the renewal notice (§ 56 Abs. 3 S. 2 TKG) is due: `lead_days` before the
/// last day to cancel. `None` if the contract does not renew tacitly.
pub fn renewal_notice_due(terms: &Terms, lead_days: u16) -> Option<Date> {
    if !terms.renews {
        return None;
    }
    last_day_to_cancel(terms)?.checked_sub(Duration::days(i64::from(lead_days)))
}

/// Whether on `on` the contract has renewed into an indefinite contract.
pub fn is_renewed(terms: &Terms, on: Date) -> bool {
    terms.renews && initial_term_end(terms).is_some_and(|end| on > end)
}

/// Which rule decided a termination date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Basis {
    /// A reviewer verified an extraordinary termination and its effective date.
    ExtraordinaryReviewed,
    /// Received in time: the contract ends with its initial term.
    InitialTermEnd,
    /// Received too late, but the contract does not renew: it ends with its initial term.
    EndsWithoutRenewal,
    /// After tacit renewal: one month after receipt (§ 56 Abs. 3 TKG).
    RenewedOneMonth,
    /// An indefinite contract: the contractual notice after receipt.
    IndefiniteNotice,
}

/// When a termination takes effect, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Termination {
    /// The last day of the contract.
    #[serde(with = "date_str")]
    pub effective: Date,
    /// The rule that decided.
    pub basis: Basis,
    /// The legal rule id, when a law decided.
    pub rule: Option<&'static str>,
    /// Whether the customer's requested later date was used.
    pub requested_later: bool,
}

/// The effective date of a termination received on `received`, optionally for a later
/// requested date.
pub fn termination(terms: &Terms, received: Date, requested: Option<Date>) -> Termination {
    let (earliest, basis, rule) = match (initial_term_end(terms), last_day_to_cancel(terms)) {
        (Some(end), Some(last)) => {
            if received <= last {
                (end, Basis::InitialTermEnd, None)
            } else if !terms.renews {
                (end, Basis::EndsWithoutRenewal, None)
            } else {
                // Too late for the contractual notice, so the contract renews — and is
                // then terminable with one month (§ 56 Abs. 3 TKG). If that month ends
                // before the initial term does (a business contract with a longer
                // notice), the contract ends with its initial term.
                let notice = terms.notice_months.min(RENEWED_NOTICE_MONTHS);
                let after = after_event(received, notice).unwrap_or(received);
                let basis = if after <= end {
                    Basis::InitialTermEnd
                } else {
                    Basis::RenewedOneMonth
                };
                (after.max(end), basis, Some(rules::TKG_56_3_RENEWED.id))
            }
        }
        _ => (
            after_event(received.max(terms.start), terms.notice_months).unwrap_or(received),
            Basis::IndefiniteNotice,
            None,
        ),
    };
    match requested {
        Some(r) if r > earliest => Termination {
            effective: r,
            basis,
            rule,
            requested_later: true,
        },
        _ => Termination {
            effective: earliest,
            basis,
            rule,
            requested_later: false,
        },
    }
}

/// How a document addresses the customer: formal „Sie" or informal „du".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Salutation {
    /// „Sie", the default.
    #[default]
    Sie,
    /// „du".
    Du,
}

impl Salutation {
    /// Parses `sie` or `du`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "sie" => Some(Self::Sie),
            "du" => Some(Self::Du),
            _ => None,
        }
    }

    /// Picks the formal or the informal wording.
    pub fn pick<'a>(self, sie: &'a str, du: &'a str) -> &'a str {
        match self {
            Self::Sie => sie,
            Self::Du => du,
        }
    }
}

/// The TK-TransparenzV § 4 contract block for a consumer bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransparencyBlock {
    /// Contract start.
    #[serde(with = "date_str")]
    pub start: Date,
    /// The current end of the minimum term, while it runs.
    pub minimum_term_end: Option<String>,
    /// The notice period, in words.
    pub notice: String,
    /// The last day a termination must arrive to prevent renewal, while it is ahead.
    pub last_day_to_cancel: Option<String>,
    /// [`Self::minimum_term_end`] as a date.
    #[serde(with = "crate::period::opt_date_str")]
    pub minimum_term_end_on: Option<Date>,
    /// [`Self::last_day_to_cancel`] as a date.
    #[serde(with = "crate::period::opt_date_str")]
    pub last_day_to_cancel_on: Option<Date>,
    /// Whether the contract has renewed into an indefinite contract.
    pub renewed: bool,
    /// The block's lines, in German, ready for the bill.
    pub lines: Vec<String>,
    /// The rule that requires it.
    pub rule: &'static str,
}

/// The contract block every consumer bill carries (TK-TransparenzV § 4), as of `on`,
/// addressed as the customer chose.
///
/// `None` for contracts with an initial term of one month or less, which the ordinance
/// exempts.
pub fn transparency(terms: &Terms, on: Date, you: Salutation) -> Option<TransparencyBlock> {
    if terms.initial_months <= 1 {
        return None;
    }
    let end = initial_term_end(terms)?;
    let last = last_day_to_cancel(terms)?;
    let renewed = is_renewed(terms, on);
    let mut lines = vec![format!("Vertragsbeginn: {}", german(terms.start))];
    let (minimum_term_end, notice, last_day, end_on, last_on) = if on <= end {
        lines.push(format!("Mindestvertragslaufzeit bis: {}", german(end)));
        let notice = months_words(terms.notice_months) + " zum Ende der Mindestvertragslaufzeit";
        lines.push(format!("Kündigungsfrist: {notice}"));
        let last_day = (terms.renews && on <= last).then(|| {
            lines.push(format!(
                "Damit sich der Vertrag nicht verlängert, muss {} Kündigung spätestens am {} bei uns eingehen.",
                you.pick("Ihre", "deine"),
                german(last)
            ));
            german(last)
        });
        let last_on = last_day.is_some().then_some(last);
        (Some(german(end)), notice, last_day, Some(end), last_on)
    } else if renewed {
        lines.push("Mindestvertragslaufzeit: abgelaufen, der Vertrag läuft unbefristet".to_owned());
        let notice = "jederzeit mit einer Frist von einem Monat".to_owned();
        lines.push(format!("Kündigungsfrist: {notice}"));
        (None, notice, None, None, None)
    } else {
        lines.push(format!("Vertragsende: {}", german(end)));
        (None, "keine".to_owned(), None, None, None)
    };
    lines.push(format!(
        "Informationen zum Anbieterwechsel {} auf www.bundesnetzagentur.de.",
        you.pick("finden Sie", "findest du")
    ));
    Some(TransparencyBlock {
        start: terms.start,
        minimum_term_end,
        notice,
        last_day_to_cancel: last_day,
        minimum_term_end_on: end_on,
        last_day_to_cancel_on: last_on,
        renewed,
        lines,
        rule: rules::TKTV_4_BLOCK.id,
    })
}

fn months_words(n: u16) -> String {
    match n {
        0 => "keine".to_owned(),
        1 => "1 Monat".to_owned(),
        n => format!("{n} Monate"),
    }
}

/// Whether an add-on with its own minimum term may be added (§ 66 Abs. 3 TKG).
///
/// Returns `Ok(None)` when the add-on ends within the contract's initial term (or the
/// contract is indefinite), `Ok(Some(months))` with the contract's new initial term when
/// it extends the term and the customer consented, and a refusal otherwise.
pub fn addon_extension(
    terms: &Terms,
    addon_start: Date,
    addon_months: u16,
    consent: bool,
) -> Result<Option<u16>, Refusal> {
    let (Some(end), Some(addon_end)) =
        (initial_term_end(terms), term_end(addon_start, addon_months))
    else {
        return Ok(None);
    };
    if addon_end <= end {
        return Ok(None);
    }
    if !consent {
        return Err(Refusal::new(
            codes::CONTRACT_ADDON_EXTENDS_TERM,
            format!(
                "the add-on runs until {}, beyond the contract's term ending {}",
                german(addon_end),
                german(end)
            ),
        )
        .rule(rules::TKG_66_3_ADDON.id)
        .fix("record the customer's express consent to the longer term, or shorten the add-on"));
    }
    let mut months = terms.initial_months;
    while term_end(terms.start, months).is_some_and(|e| e < addon_end) {
        months = months.checked_add(1).ok_or_else(|| {
            Refusal::new(
                codes::CONTRACT_INVALID_TERMS,
                "the extended term is out of range",
            )
        })?;
    }
    Ok(Some(months))
}

/// A subscription's lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubscriptionState {
    /// Ordered, not yet active.
    Ordered,
    /// Active and billed.
    Active,
    /// Blocked or throttled by the network, still under contract.
    Restricted,
    /// A termination is recorded; active until its effective date.
    Terminating,
    /// Ended.
    Ended,
    /// Never became effective; nothing is billed.
    Voided,
}

impl SubscriptionState {
    /// The stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ordered => "ordered",
            Self::Active => "active",
            Self::Restricted => "restricted",
            Self::Terminating => "terminating",
            Self::Ended => "ended",
            Self::Voided => "voided",
        }
    }

    /// Parses the stored name.
    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Ordered,
            Self::Active,
            Self::Restricted,
            Self::Terminating,
            Self::Ended,
            Self::Voided,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
    }
}

/// A lifecycle event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Transition {
    /// The service starts.
    Activate,
    /// The contract never became effective.
    Void,
    /// The network blocks or throttles.
    Restrict,
    /// The block is lifted.
    Lift,
    /// A termination is recorded.
    Terminate,
    /// The termination took effect.
    End,
}

/// Applies a lifecycle transition, or refuses it.
pub fn transition(
    state: SubscriptionState,
    event: Transition,
) -> Result<SubscriptionState, Refusal> {
    use SubscriptionState as S;
    use Transition as T;
    let next = match (state, event) {
        (S::Ordered, T::Activate) | (S::Restricted, T::Lift) => S::Active,
        (S::Ordered, T::Void) => S::Voided,
        (S::Active, T::Restrict) => S::Restricted,
        (S::Active | S::Restricted, T::Terminate) => S::Terminating,
        (S::Terminating, T::End) => S::Ended,
        _ => {
            return Err(Refusal::new(
                codes::SUBSCRIPTION_TRANSITION,
                format!(
                    "a subscription in state {} cannot {event:?}",
                    state.as_str()
                ),
            ));
        }
    };
    Ok(next)
}
