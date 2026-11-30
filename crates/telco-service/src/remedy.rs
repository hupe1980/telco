//! Commands handed to the service that owns a reviewed remedy.
use serde::{Deserialize, Serialize};
use telco_core::period::date_str;
use time::Date;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credit {
    pub id: Uuid,
    pub account: Uuid,
    pub bill: Uuid,
    pub line: i32,
    pub amount_cents: i64,
    pub line_cents: i64,
    pub due_cents: i64,
    pub remaining_line_cents: i64,
    pub reviewer: String,
    #[serde(with = "date_str")]
    pub approved_on: Date,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Switch {
    pub id: Uuid,
    pub account: Uuid,
    pub subscription: Uuid,
    pub current: serde_json::Value,
    pub plan: String,
    #[serde(with = "date_str")]
    pub from: Date,
    pub reviewer: String,
    /// Immutable content hash of the quote reviewed by the named decision maker.
    pub reviewed_book_hash: String,
    /// Current catalog hash, refreshed for each attempt to apply the command.
    pub published_book_hash: Option<String>,
    pub consent_reference: String,
}
