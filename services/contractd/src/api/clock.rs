//! The test clock. Setting it runs contractd's passes for the new day and then delivers
//! every resulting event before answering, so a caller that sets billd's clock next
//! finds billd's projection current (the clock in dependency order).

use axum::Json;
use axum::extract::State;
use serde::Deserialize;
use serde_json::{Value, json};
use telco_core::period::date_str;
use time::Date;

use super::{AppState, Body};
use crate::passes;
use telco_service::problem::Problem;

pub async fn get(State(s): State<AppState>) -> Json<Value> {
    Json(json!({ "today": telco_core::period::iso(s.today()), "kind": "test" }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetClock {
    #[serde(with = "date_str")]
    today: Date,
}

/// Sets the test clock, runs the passes for the new day, then drains deliveries.
pub async fn set(
    State(s): State<AppState>,
    Body(b): Body<SetClock>,
) -> Result<Json<Value>, Problem> {
    s.clock.set(b.today);
    let report = passes::run_all(&s.pool, b.today, s.lead_days).await?;
    let drained = telco_service::delivery::drain(&s.pool, &s.hub, true).await?;
    Ok(Json(json!({
        "today": telco_core::period::iso(b.today),
        "kind": "test",
        "passes": report,
        "delivered": drained.delivered,
        "behind": drained.behind,
    })))
}
