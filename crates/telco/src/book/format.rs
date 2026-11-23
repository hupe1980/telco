//! The file format a tariff author writes: serde shapes that refuse unknown keys.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::units::Measure;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileDto {
    /// The book header (only in `book.toml`).
    pub book: Option<HeaderDto>,
    /// Tax schedules.
    #[serde(default)]
    pub tax: BTreeMap<String, TaxDto>,
    /// Usage kinds.
    #[serde(default)]
    pub kind: BTreeMap<String, KindDto>,
    /// Plans (tariffs).
    #[serde(default)]
    pub plan: BTreeMap<String, PlanDto>,
    /// Golden tests: a scenario and the bill it must produce.
    #[serde(default)]
    pub test: BTreeMap<String, TestDto>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HeaderDto {
    /// The book's id, e.g. `example-fibre`.
    pub id: String,
    /// The version a subscription pins, e.g. `2026-11`.
    pub version: String,
    /// `gross` (prices include VAT, consumer books) or `net`.
    pub prices: crate::book::Prices,
    /// Always `EUR`.
    pub currency: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxDto {
    /// The rates over time.
    pub rates: Vec<TaxRateDto>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxRateDto {
    /// From this day, `YYYY-MM-DD`.
    pub from: String,
    /// The rate, e.g. `"19"`.
    pub percent: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KindDto {
    /// How the bill names it, e.g. „Anrufe in Mobilfunknetze".
    pub label: String,
    /// What it counts.
    pub measure: Measure,
    /// Whether it is a regulated intra-EU communication.
    pub eu: Option<crate::book::Eu>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlanDto {
    /// The tariff's name on the bill, e.g. „Glasfaser 1000".
    pub name: String,
    /// A tax schedule id from `[tax.*]`.
    pub tax: String,
    /// Usage kinds the plan includes at zero (a flat), still traced.
    #[serde(default)]
    pub included: Vec<String>,
    /// Monthly charges, billed in advance, prorated by day.
    #[serde(default)]
    pub recurring: BTreeMap<String, RecurringDto>,
    /// Charges billed once.
    #[serde(default, rename = "one-off")]
    pub one_off: BTreeMap<String, OneOffDto>,
    /// Priced usage, billed in arrears.
    #[serde(default)]
    pub usage: BTreeMap<String, UsageDto>,
    /// Included units, used before usage is priced.
    #[serde(default)]
    pub allowance: BTreeMap<String, AllowanceDto>,
    /// Discounts on recurring charges for some months.
    #[serde(default)]
    pub discount: BTreeMap<String, DiscountDto>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecurringDto {
    /// The line's label.
    pub label: String,
    /// Per month, as a decimal string, e.g. `"49.99"`.
    pub amount: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OneOffDto {
    /// The line's label.
    pub label: String,
    /// Once, as a decimal string.
    pub amount: String,
    /// When it is billed.
    #[serde(default)]
    pub on: crate::book::OneOffOn,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageDto {
    /// The line's label.
    pub label: String,
    /// Usage kinds priced here (default: the key).
    pub kinds: Option<Vec<String>>,
    /// Price per unit (`per`), unless tiered.
    pub price: Option<String>,
    /// The unit priced, e.g. `"1 min"` or `"1 GB"`.
    pub per: String,
    /// Rounding, e.g. `"60/60"`: printed on the bill.
    pub round: String,
    /// Price tiers by quantity.
    #[serde(default)]
    pub tiers: Vec<TierDto>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TierDto {
    /// Upper bound of the tier (none: the rest).
    pub up_to: Option<String>,
    /// Price per unit in this tier.
    pub price: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AllowanceDto {
    /// The line's label.
    pub label: String,
    /// Usage kinds it covers.
    pub kinds: Vec<String>,
    /// Included quantity, e.g. `"10 GB"`.
    pub units: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DiscountDto {
    /// The line's label, e.g. „Aktionsrabatt".
    pub label: String,
    /// A fixed amount off per month, negative, e.g. `"-30.00"`.
    pub amount: Option<String>,
    /// Or a percentage off.
    pub percent: Option<String>,
    /// The recurring charge it applies to.
    pub scope: String,
    /// For how many months from the start.
    pub months: u16,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestDto {
    /// The plan rated.
    pub plan: String,
    /// Contract start, `YYYY-MM-DD`.
    pub start: String,
    /// Contract end, if any.
    pub end: Option<String>,
    /// The month, `YYYY-MM`.
    pub period: String,
    /// Usage records.
    #[serde(default)]
    pub usage: Vec<TestUsageDto>,
    /// Expected lines: `[label, amount]` in order.
    pub lines: Vec<(String, String)>,
    /// Expected totals.
    pub totals: Option<TestTotalsDto>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestUsageDto {
    /// A record id.
    pub id: String,
    /// The usage kind.
    pub kind: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// In the kind's measure (seconds, bytes, events).
    pub quantity: u64,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestTotalsDto {
    /// Expected gross.
    pub gross: String,
    /// Expected VAT.
    pub vat: String,
    /// Expected net.
    pub net: String,
}
