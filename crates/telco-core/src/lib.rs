//! # telco-core
//!
//! The rating core of a telecom BSS: a price book a tariff author can test, and a pure
//! function whose every cent can say why.
//!
//! - [`compile`] turns a directory of TOML files into a validated, content-hashed
//!   [`PriceBook`].
//! - [`rate()`] prices one subscription for one calendar month — recurring charges in
//!   advance, one-offs, discounts, usage with per-event unit rounding, allowances and
//!   tiers — into [`Charge`]s, each with a [`Trace`] and a German explanation.
//! - [`totals()`] rounds each line once and computes VAT per rate: extracted from the
//!   gross total in a gross book, added to the net total in a net book.
//! - [`run_golden`] runs the book's own golden tests.
//! - [`bill::compose`] composes a month's bill: advance charges, corrections of the month
//!   before, usage in arrears.
//! - [`explain::explain`] recomputes a sealed bill and states, for each line, the claims
//!   that make it up with their evidence, or what is missing to prove it.
//! - [`contract`] computes the dates contract law derives from a contract's terms —
//!   end of term, last day to cancel, termination, renewal, the bill's contract block —
//!   each naming the rule that decided, and the subscription lifecycle.
//! - [`delivery`] says where a business's e-invoice can go: PEPPOL, a Leitweg-ID or e-mail.
//!
//! The crate reads no clock, file, environment or network, contains no `unsafe` and no
//! floating point, and iterates only ordered collections: equal inputs give
//! byte-identical output.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod bill;
pub mod book;
pub mod contract;
pub mod delivery;
pub mod diff;
pub mod document;
pub mod explain;
pub mod golden;
pub mod money;
pub mod period;
pub mod quote;
pub mod rate;
pub mod refusal;
pub mod replay;
pub mod rules;
#[cfg(feature = "schema")]
pub mod schema;
pub mod totals;
pub mod trace;
pub mod units;

pub use book::{Limits, PriceBook, Prices, compile, compile_with_limits};
pub use golden::{GoldenResult, GoldenTest, run_golden};
pub use period::Period;
pub use rate::{Charge, ChargeKind, PeriodState, Rated, Subscription, UsageRecord, Window, rate};
pub use refusal::Refusal;
pub use totals::{Line, RateTotal, Totals, totals, totals_for};
pub use trace::Trace;

/// Re-exported so callers can construct and read amounts without a direct dependency.
pub use rust_decimal::Decimal;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

/// Every page of the documentation site, compiled and run as doctests.
#[cfg(doctest)]
mod site_doctests {
    #[doc = include_str!("../../../site/content/docs/getting-started.md")]
    struct GettingStarted;
    #[doc = include_str!("../../../site/content/docs/pricebook.md")]
    struct Pricebook;
    #[doc = include_str!("../../../site/content/docs/rating.md")]
    struct Rating;
    #[doc = include_str!("../../../site/content/docs/totals.md")]
    struct Totals;
    #[doc = include_str!("../../../site/content/docs/explanations.md")]
    struct Explanations;
    #[doc = include_str!("../../../site/content/docs/golden-tests.md")]
    struct GoldenTests;
    #[doc = include_str!("../../../site/content/docs/refusals.md")]
    struct Refusals;
    #[doc = include_str!("../../../site/content/docs/cli.md")]
    struct Cli;
    #[doc = include_str!("../../../site/content/docs/design.md")]
    struct Design;
    #[doc = include_str!("../../../site/content/docs/contracts.md")]
    struct Contracts;
    #[doc = include_str!("../../../site/content/docs/billing.md")]
    struct Billing;
    #[doc = include_str!("../../../site/content/docs/letters.md")]
    struct Letters;
}
