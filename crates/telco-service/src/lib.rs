//! Build a service that speaks telco's contract on axum and PostgreSQL.
//!
//! telco's own daemons (`contractd`, `billd`, …) are thin shells over these modules:
//! API keys and roles, RFC 9457 problems, the injected business clock, one schema and
//! role pair per service, a fact and its event in one transaction (the outbox), the
//! `CloudEvents` feed with Subscriptions API filters, Standard Webhooks delivery and inbox,
//! probes, metrics and MCP. Nothing here knows a contract or a bill.
//!
//! `examples/notice.rs` is a complete service in under 250 lines; the guide is
//! <https://hupe1980.github.io/telco/docs/build-a-service/>.

pub mod auth;
pub mod clock;
pub mod config;
pub mod db;
pub mod delivery;
pub mod extract;
pub mod facts;
pub mod feed;
pub mod filter;
pub mod health;
pub mod idempotency;
pub mod inbox;
pub mod mcp;
pub mod ops;
pub mod page;
pub mod problem;
pub mod provenance;
pub mod slots;
pub mod source;
pub mod telemetry;
#[cfg(feature = "testing")]
pub mod testing;
pub mod webhook;
pub mod webhooks;

pub use problem::Problem;

pub mod compensation;
pub mod remedy;

pub mod books;
