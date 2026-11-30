//! `billd`: price books, usage, the open bill, the seal, documents and e-invoices,
//! credit notes and ledger posting — billed from a projection of contract facts that
//! arrive as signed events at `/inbox` and are read back from their source.
//!
//! The source is contractd or anything standing where it stands. The library target
//! exists so the integration tests drive the same router the binary serves.

pub(crate) mod answers;
pub mod api;
pub mod billing;
pub mod books;
pub mod config;
pub(crate) mod contacts;
pub mod documents;
pub mod ledger;
pub mod mcp;
pub mod migration;
pub(crate) mod mobile_policy;
pub(crate) mod online;
pub mod passes;
pub mod prepaid;
pub mod projection;
pub mod proposals;
mod public_mcp;
mod selfcare;
pub mod source;

pub use api::{AppState, router};

/// Run the billing side of fixed-line traffic retention independently of any feeder.
pub async fn purge_voice_evidence(
    state: &AppState,
) -> Result<u64, telco_service::problem::Problem> {
    api::voice_facts::sweep(state).await
}
pub use telco_events as events;
pub use telco_service::{auth, clock, db, problem};

/// billd's schema: the projection, the bills, the shared history, the inbox.
pub const SCHEMA: telco_service::db::Schema = telco_service::db::Schema {
    name: "billd",
    sql: &[
        include_str!("../migrations/schema.sql"),
        telco_service::inbox::SQL,
        telco_service::delivery::SQL,
        telco_service::webhooks::SQL,
        telco_service::idempotency::SQL,
    ],
    history: &[
        "online_months",
        "online_reports",
        "online_copies",
        "agent_evidence",
        "agent_answers",
        "prepaid_ratings",
        "prepaid_enrollments",
        "prepaid_subscriptions",
        "bills",
        "bill_charges",
        "bill_files",
        "bill_replays",
        "bill_objections",
        "bill_objection_answers",
        "bill_objection_resolutions",
        "bill_mail_reads",
        "inbox",
        "classified_voice_deliveries",
        "billing_estate",
        "invoice_dispatches",
        "voice_dedup",
        "mobile_batches",
        "mobile_records",
        "mobile_mappings",
        "mobile_retries",
        "mobile_dispositions",
        "mobile_meter_coverage",
        "mobile_warning_deliveries",
        "mobile_roaming_controls",
        "mobile_roaming_spend_receipts",
        "migration_accounts",
        "migration_charges",
        "migration_tariffs",
    ],
};
