//! `contractd`: customers, billing accounts, contracts and subscriptions over
//! `PostgreSQL`, their lifecycle passes on an injected clock, the renewal notice — and
//! the events of all of it, delivered in order to every subscriber.
//!
//! A CRM can stand where contractd stands: billd needs only the events and the four
//! reads (customer, billing account, contract, subscription). The library target exists
//! so the integration tests drive the same router the binary serves.

pub mod api;
pub mod config;
pub mod erasure;
pub mod letters;
pub mod lifecycle;
pub mod mail;
pub mod mcp;
pub mod migration;
pub mod passes;
pub mod profiles;
pub mod roles;
pub mod signup;
pub mod store;

pub use api::{AppState, router};
pub use telco_events as events;
pub use telco_service::{auth, clock, db, problem};

/// contractd's schema: its tables, the shared history, the delivery cursors.
pub const SCHEMA: telco_service::db::Schema = telco_service::db::Schema {
    name: "contractd",
    sql: &[
        include_str!("../migrations/schema.sql"),
        telco_service::delivery::SQL,
        telco_service::webhooks::SQL,
        telco_service::idempotency::SQL,
        telco_service::inbox::SQL,
    ],
    history: &[
        "agent_plan_changes",
        "migration_receipts",
        // migration_mandates and appointment_evidence: append-only by their triggers,
        // which let an erasure remove the mandate reference and the field's free text.
        "outage_cases",
        "outage_observations",
        "outage_claims",
        "outage_reviews",
        "outage_awards",
        "appointment_cases",
        "appointment_decisions",
        "appointment_awards",
        "erasures",
        "erasure_requests",
        "erasure_answers",
    ],
};
