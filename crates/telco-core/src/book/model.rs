//! The compiled, validated price book.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::Date;

use crate::golden::GoldenTest;
use crate::money::dec_str;
use crate::period::date_str;
use crate::units::{Measure, UnitRounding};

/// Whether a book's prices include VAT.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Prices {
    /// Prices include VAT; VAT is extracted from the gross total (consumer brands).
    Gross,
    /// Prices exclude VAT; VAT is added on the net total (business brands).
    Net,
}

/// Whether a usage kind is a regulated intra-EU communication.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Eu {
    /// An intra-EU call, capped per minute.
    Call,
    /// An intra-EU SMS, capped per message.
    Sms,
}

/// When a one-off charge is billed.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OneOffOn {
    /// In the period containing the contract start.
    #[default]
    Start,
    /// In the period containing the contract end.
    End,
}

/// A compiled price book: validated, typed and content-hashed.
///
/// Build one with [`compile`](crate::compile).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PriceBook {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) prices: Prices,
    pub(crate) currency: String,
    pub(crate) taxes: BTreeMap<String, TaxSchedule>,
    pub(crate) kinds: BTreeMap<String, UsageKind>,
    pub(crate) plans: BTreeMap<String, Plan>,
    #[serde(skip)]
    pub(crate) tests: Vec<GoldenTest>,
    #[serde(skip)]
    pub(crate) hash: String,
}

impl PriceBook {
    /// The book's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The author's version label.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The canonical content hash, `sha256:<hex>`.
    pub fn hash(&self) -> &str {
        &self.hash
    }

    /// Gross or net prices.
    pub fn prices(&self) -> Prices {
        self.prices
    }

    /// The currency (EUR).
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// A plan by id.
    pub fn plan(&self, id: &str) -> Option<&Plan> {
        self.plans.get(id)
    }

    /// Every plan, ordered by id.
    pub fn plans(&self) -> impl Iterator<Item = (&str, &Plan)> {
        self.plans.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// A usage kind by id.
    pub fn kind(&self, id: &str) -> Option<&UsageKind> {
        self.kinds.get(id)
    }

    /// A tax schedule by id.
    pub fn tax(&self, id: &str) -> Option<&TaxSchedule> {
        self.taxes.get(id)
    }

    /// The golden tests, ordered by name.
    pub fn tests(&self) -> &[GoldenTest] {
        &self.tests
    }
}

/// A VAT rate schedule: rates with the date from which each applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaxSchedule {
    /// Rates, strictly increasing by `from`.
    pub rates: Vec<TaxRate>,
}

impl TaxSchedule {
    /// The rate valid on `date`, if any.
    pub fn rate_on(&self, date: Date) -> Option<Decimal> {
        self.rates
            .iter()
            .rev()
            .find(|r| r.from <= date)
            .map(|r| r.percent)
    }

    /// The dates in `(from, to]` on which the rate changes.
    pub fn changes_within(&self, from: Date, to: Date) -> impl Iterator<Item = Date> + '_ {
        self.rates
            .iter()
            .map(|r| r.from)
            .filter(move |d| *d > from && *d <= to)
    }
}

/// One rate of a [`TaxSchedule`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaxRate {
    /// The first day the rate applies.
    #[serde(with = "date_str")]
    pub from: Date,
    /// The rate in percent.
    #[serde(with = "dec_str")]
    pub percent: Decimal,
}

/// A usage kind the book declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageKind {
    /// German label.
    pub label: String,
    /// What it counts.
    pub measure: Measure,
    /// Whether it is a regulated intra-EU communication.
    pub eu: Option<Eu>,
}

/// A plan a subscription subscribes to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    /// The plan's name.
    pub name: String,
    /// The tax schedule id.
    pub tax: String,
    /// Kinds included in a flat (rated at zero, still traced).
    pub included: BTreeSet<String>,
    /// Monthly charges, billed in advance and prorated by day.
    pub recurring: BTreeMap<String, Recurring>,
    /// One-off charges.
    pub one_off: BTreeMap<String, OneOff>,
    /// Usage charges.
    pub usage: BTreeMap<String, UsageCharge>,
    /// Allowances of included units per period.
    pub allowances: BTreeMap<String, Allowance>,
    /// Discounts and promotions.
    pub discounts: BTreeMap<String, Discount>,
}

impl Plan {
    /// The usage charge that prices `kind`, if any.
    pub fn usage_for(&self, kind: &str) -> Option<(&str, &UsageCharge)> {
        self.usage
            .iter()
            .find(|(_, c)| c.kinds.contains(kind))
            .map(|(k, c)| (k.as_str(), c))
    }

    /// The allowance that covers `kind`, if any.
    pub fn allowance_for(&self, kind: &str) -> Option<(&str, &Allowance)> {
        self.allowances
            .iter()
            .find(|(_, a)| a.kinds.contains(kind))
            .map(|(k, a)| (k.as_str(), a))
    }
}

/// A monthly charge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recurring {
    /// German label on the bill.
    pub label: String,
    /// The monthly amount.
    #[serde(with = "dec_str")]
    pub amount: Decimal,
}

/// A one-off charge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OneOff {
    /// German label on the bill.
    pub label: String,
    /// The amount.
    #[serde(with = "dec_str")]
    pub amount: Decimal,
    /// When it is billed.
    pub on: OneOffOn,
}

/// A usage charge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageCharge {
    /// German label on the bill.
    pub label: String,
    /// The kinds it prices.
    pub kinds: BTreeSet<String>,
    /// The kinds' common measure.
    pub measure: Measure,
    /// Prices by tier; a single open tier for a flat price.
    pub tiers: Vec<Tier>,
    /// The quantity the price is stated for, in base units.
    pub per: u64,
    /// Rounding of each event's quantity.
    pub round: UnitRounding,
}

/// One tier of a graduated price.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tier {
    /// Upper bound of cumulative billable units in the period; `None` for the last.
    pub up_to: Option<u64>,
    /// The price per [`UsageCharge::per`].
    #[serde(with = "dec_str")]
    pub price: Decimal,
}

/// Included units per period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Allowance {
    /// German label.
    pub label: String,
    /// The kinds that draw on it.
    pub kinds: BTreeSet<String>,
    /// Units per period.
    pub units: u64,
}

/// A discount or promotion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Discount {
    /// German label on the bill.
    pub label: String,
    /// A fixed (negative) amount per month or a percentage.
    pub value: DiscountValue,
    /// What it reduces.
    pub scope: DiscountScope,
    /// For how many months from the contract start month.
    pub months: u16,
}

/// The size of a discount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum DiscountValue {
    /// A negative amount per month.
    Amount(#[serde(with = "dec_str")] Decimal),
    /// A percentage off.
    Percent(#[serde(with = "dec_str")] Decimal),
}

/// What a discount reduces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "item", rename_all = "lowercase")]
pub enum DiscountScope {
    /// One recurring item.
    Item(String),
    /// All recurring items together.
    Recurring,
}
