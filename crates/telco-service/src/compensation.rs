//! Approved compensation: contractd decides it, billd credits it.
use serde::{Deserialize, Serialize};

/// An immutable approval read by billd from the contract service. Its case id
/// identifies both the funding decision and the credit handed to the account system.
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

/// A compensation the account system has accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompensationReceipt {
    /// The case.
    pub id: uuid::Uuid,
    /// Billing account credited.
    pub account: uuid::Uuid,
    /// The EUR amount credited.
    #[serde(
        serialize_with = "telco_core::money::cents::serialize",
        deserialize_with = "approved_amount"
    )]
    pub amount: telco_core::Decimal,
    /// The credit's name at the account system.
    pub reference: String,
    /// The day it was accepted.
    #[serde(with = "telco_core::period::date_str")]
    pub accepted_on: time::Date,
}

impl CompensationReceipt {
    /// Whether this is the receipt of `award`.
    #[must_use]
    pub fn confirms(&self, award: &CompensationAward) -> bool {
        (self.id, self.account, self.amount) == (award.id, award.account, award.amount)
    }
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
