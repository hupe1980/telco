//! [`Refusal`]: the one error type, with a stable machine-readable code.

use std::fmt;

use serde::Serialize;

/// Why a book could not be compiled, a period could not be rated or charges could not
/// be totalled.
///
/// The [`code`](Self::code) is stable: it never changes meaning and is the key callers
/// match on. The message is for people and may be reworded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    /// The stable code, one of the constants in [`codes`].
    pub code: &'static str,
    /// What is wrong, in one sentence.
    pub message: String,
    /// Where: `file:line:column`, a key path such as `plan.basic.usage.calls`, or a usage id.
    pub at: Option<String>,
    /// How to fix it, when there is a clear fix.
    pub fix: Option<String>,
    /// The legal rule that refused, when a law did (an id from [`crate::rules`]).
    pub rule: Option<&'static str>,
}

impl Refusal {
    /// A refusal with a code and a message.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            at: None,
            fix: None,
            rule: None,
        }
    }

    /// Names where the problem is.
    #[must_use]
    pub fn at(mut self, at: impl Into<String>) -> Self {
        self.at = Some(at.into());
        self
    }

    /// Names how to fix it.
    #[must_use]
    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    /// Names the legal rule that refused.
    #[must_use]
    pub fn rule(mut self, rule: &'static str) -> Self {
        self.rule = Some(rule);
        self
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)?;
        if let Some(at) = &self.at {
            write!(f, "\n  --> {at}")?;
        }
        if let Some(rule) = self.rule {
            write!(f, "\n  = rule: {rule}")?;
        }
        if let Some(fix) = &self.fix {
            write!(f, "\n  = fix: {fix}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Refusal {}

/// The stable refusal codes.
pub mod codes {
    /// A file is not valid UTF-8 or TOML.
    pub const BOOK_PARSE: &str = "book.parse";
    /// A key the format does not define.
    pub const BOOK_UNKNOWN_KEY: &str = "book.unknown-key";
    /// A required key or `book.toml` is missing.
    pub const BOOK_MISSING: &str = "book.missing";
    /// A value has the wrong form.
    pub const BOOK_INVALID_VALUE: &str = "book.invalid-value";
    /// The same id is defined twice.
    pub const BOOK_DUPLICATE: &str = "book.duplicate";
    /// A reference to something the book does not define.
    pub const BOOK_REFERENCE: &str = "book.reference";
    /// Kinds of different measures in one charge or allowance.
    pub const BOOK_MEASURE_MISMATCH: &str = "book.measure-mismatch";
    /// A negative amount outside a discount.
    pub const BOOK_NEGATIVE_PRICE: &str = "book.negative-price";
    /// A size, count or magnitude limit is exceeded.
    pub const BOOK_LIMIT: &str = "book.limit";
    /// An intra-EU call or SMS price above the regulated cap.
    pub const BOOK_EU_CAP: &str = "book.eu-cap";
    /// The subscription's plan is not in the book.
    pub const RATE_UNKNOWN_PLAN: &str = "rate.unknown-plan";
    /// A usage kind the plan neither prices nor includes.
    pub const RATE_UNPRICED_KIND: &str = "rate.unpriced-kind";
    /// A usage kind the book does not define.
    pub const RATE_UNKNOWN_KIND: &str = "rate.unknown-kind";
    /// A usage record dated outside the period or the contract.
    pub const RATE_OUTSIDE_PERIOD: &str = "rate.outside-period";
    /// Two usage records with the same id in one call.
    pub const RATE_DUPLICATE_USAGE: &str = "rate.duplicate-usage";
    /// A usage record without an id.
    pub const RATE_EMPTY_ID: &str = "rate.empty-id";
    /// A batch that is not later than the period state's last record.
    pub const RATE_OUT_OF_ORDER: &str = "rate.out-of-order";
    /// No tax rate is valid on a date.
    pub const RATE_NO_TAX_RATE: &str = "rate.no-tax-rate";
    /// An amount or quantity exceeds the representable range.
    pub const RATE_OVERFLOW: &str = "rate.overflow";
    /// The subscription ends before it starts.
    pub const RATE_INVALID_SUBSCRIPTION: &str = "rate.invalid-subscription";
    /// Charges from different books were totalled together.
    pub const TOTALS_MIXED_BOOKS: &str = "totals.mixed-books";
    /// A value outside the library's own input forms (a period string, a date).
    pub const INPUT_INVALID: &str = "input.invalid";
    /// A consumer contract's initial term exceeds 24 months.
    pub const CONTRACT_TERM_TOO_LONG: &str = "contract.term-too-long";
    /// A consumer contract's notice before the end of the initial term exceeds one month.
    pub const CONTRACT_NOTICE_TOO_LONG: &str = "contract.notice-too-long";
    /// Contract terms out of range.
    pub const CONTRACT_INVALID_TERMS: &str = "contract.invalid-terms";
    /// An add-on would extend the contract's term without the customer's consent.
    pub const CONTRACT_ADDON_EXTENDS_TERM: &str = "contract.addon-extends-term";
    /// A subscription pins a price-book version that is not loaded.
    pub const BILL_UNKNOWN_BOOK: &str = "bill.unknown-book";
    /// One bill would mix gross and net price books.
    pub const BILL_MIXED_PRICES: &str = "bill.mixed-prices";
    /// The operator's data lacks a field a bill must carry, or a field is invalid.
    pub const DOCUMENT_ISSUER: &str = "document.issuer-invalid";
    /// A payment method is incomplete or carries an invalid IBAN.
    pub const DOCUMENT_PAYMENT: &str = "document.payment-invalid";
    /// The letter does not apply to this contract.
    pub const LETTER_NOT_APPLICABLE: &str = "letter.not-applicable";
    /// A subscription lifecycle transition that is not allowed.
    pub const SUBSCRIPTION_TRANSITION: &str = "subscription.transition";

    /// Every code, for documentation and tests.
    pub const ALL: &[&str] = &[
        BOOK_PARSE,
        BOOK_UNKNOWN_KEY,
        BOOK_MISSING,
        BOOK_INVALID_VALUE,
        BOOK_DUPLICATE,
        BOOK_REFERENCE,
        BOOK_MEASURE_MISMATCH,
        BOOK_NEGATIVE_PRICE,
        BOOK_LIMIT,
        BOOK_EU_CAP,
        RATE_UNKNOWN_PLAN,
        RATE_UNPRICED_KIND,
        RATE_UNKNOWN_KIND,
        RATE_OUTSIDE_PERIOD,
        RATE_DUPLICATE_USAGE,
        RATE_EMPTY_ID,
        RATE_OUT_OF_ORDER,
        RATE_NO_TAX_RATE,
        RATE_OVERFLOW,
        RATE_INVALID_SUBSCRIPTION,
        TOTALS_MIXED_BOOKS,
        INPUT_INVALID,
        CONTRACT_TERM_TOO_LONG,
        CONTRACT_NOTICE_TOO_LONG,
        CONTRACT_INVALID_TERMS,
        CONTRACT_ADDON_EXTENDS_TERM,
        SUBSCRIPTION_TRANSITION,
        BILL_UNKNOWN_BOOK,
        BILL_MIXED_PRICES,
        DOCUMENT_ISSUER,
        DOCUMENT_PAYMENT,
        LETTER_NOT_APPLICABLE,
    ];
}
