//! The accounting interface shared by the invoice producer and the finance service.
use serde::{Deserialize, Serialize};
/// Revenue for telecommunication services.
pub const REVENUE: &str = "Income:Telecommunication";

/// The receivable account of a billing account.
pub fn receivable(account: uuid::Uuid) -> String {
    format!("Assets:Receivables:A{}", account.simple())
}

/// The VAT liability account of a rate, e.g. `Liabilities:VAT:R19`.
pub fn vat(rate: telco_core::Decimal) -> String {
    format!(
        "Liabilities:VAT:R{}",
        rate.normalize().to_string().replace('.', "_")
    )
}

/// Debit or credit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Leg {
    /// Debit.
    Debit,
    /// Credit.
    Credit,
}

/// One posting of a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posting {
    /// The account path.
    pub account: String,
    /// Debit or credit.
    pub side: Leg,
    /// A positive amount with two decimals.
    pub amount: String,
}

/// What the seal hands to the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The idempotency key: the document number.
    pub key: String,
    /// The booking date.
    #[serde(with = "telco_core::period::date_str")]
    pub date: time::Date,
    /// `invoice` or `credit-note`.
    pub kind: String,
    /// The document's number.
    pub reference: String,
    /// The document's SHA-256, hex.
    pub sha256: String,
    /// The postings.
    pub postings: Vec<Posting>,
}

/// Immutable document metadata delivered with the balanced journal entry.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Booking {
    pub bill: uuid::Uuid,
    pub account: uuid::Uuid,
    pub cites: Option<uuid::Uuid>,
    pub gross: String,
    pub draft: Draft,
}

/// An immutable approval read by billd from the contract service. Its case id
/// identifies both the funding decision and the eventual journal entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompensationAward {
    /// Approved case.
    pub id: uuid::Uuid,
    /// Subscription to which the case belongs.
    pub subscription: uuid::Uuid,
    /// Billing account to credit.
    pub account: uuid::Uuid,
    /// Approved EUR compensation.
    #[serde(
        serialize_with = "telco_core::money::cents::serialize",
        deserialize_with = "approved_amount"
    )]
    pub amount: telco_core::Decimal,
    /// Business date of approval.
    #[serde(with = "telco_core::period::date_str")]
    pub approved_on: time::Date,
    /// Dated legal rule used in the decision.
    pub rule: String,
}

/// Confirmed compensation returned by accountingd after the journal acknowledges the entry.
#[derive(Debug, Serialize, Deserialize)]
pub struct CompensationReceipt {
    /// Frozen decision associated with this journal entry.
    #[serde(flatten)]
    pub award: CompensationAward,
    /// Outage journal entry identifier or missed-appointment document reference.
    pub reference: String,
}

fn approved_amount<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<telco_core::Decimal, D::Error> {
    let amount = telco_core::money::dec_str::deserialize(input)?;
    if amount <= telco_core::Decimal::ZERO
        || amount.round_dp(2) != amount
        || amount > telco_core::money::MAX_AMOUNT
    {
        return Err(serde::de::Error::custom(
            "expected a positive EUR amount with cent precision",
        ));
    }
    Ok(amount)
}
