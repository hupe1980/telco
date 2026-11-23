//! `billd`: price books, usage, the open bill, the seal, documents and e-invoices,
//! credit notes and ledger posting — billed from a projection of contract facts that
//! arrive as signed events at `/inbox` and are read back from their source.
//!
//! The source is contractd or anything standing where it stands. The library target
//! exists so the integration tests drive the same router the binary serves.

pub mod api;
pub mod billing;
pub mod books;
pub mod config;
pub mod documents;
pub mod ledger;
pub mod mcp;
pub mod passes;
pub mod projection;
pub mod source;

pub use api::{AppState, router};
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
    history: &["bills", "bill_charges", "bill_files", "inbox"],
};
