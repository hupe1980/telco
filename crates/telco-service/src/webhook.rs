//! Standard Webhooks, from `telco_events::webhook` (published, so a Rust subscriber
//! verifies deliveries with the code that signs them), plus the wall clock it is checked
//! against.

pub use telco_events::webhook::*;

/// The wall clock in Unix seconds: a transport timestamp, never a business date.
pub fn now_unix() -> i64 {
    crate::clock::unix_seconds()
}
