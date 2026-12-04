//! The scaffold every telco service is built from.
//!
//! Each service (`contractd`, `billd`) is a thin shell over the published crates plus
//! these modules: bearer tokens, RFC 9457 problems, the injected clock, its schema and
//! role pair, facts and events, the feed and its catalogue, Standard Webhooks delivery
//! and inbox, configuration and the MCP mounting. Nothing here knows a contract or a
//! bill.

pub mod auth;
pub mod clock;
pub mod config;
pub mod db;
pub mod delivery;
pub mod extract;
pub mod facts;
pub mod feed;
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
#[cfg(feature = "testing")]
pub mod testing;
pub mod webhook;
pub mod webhooks;

pub use problem::Problem;

pub mod finance;
pub mod remedy;
pub mod roles;

pub mod books;
