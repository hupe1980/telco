//! The test clock. Setting it runs billd's passes (seal, post) for the new day. Set
//! contractd's clock first: it delivers that day's contract facts before it answers.

use axum::Json;
use axum::extract::State;
use serde::Deserialize;
use serde_json::{Value, json};
use telco_core::period::date_str;
use telco_service::problem::Problem;
use time::Date;

use super::{AppState, Body};
use crate::passes;

pub async fn get(State(s): State<AppState>) -> Json<Value> {
    Json(json!({ "today": telco_core::period::iso(s.today()), "kind": "test" }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetClock {
    #[serde(with = "date_str")]
    today: Date,
}

/// Sets the test clock and runs the passes for the new day.
pub async fn set(
    State(s): State<AppState>,
    Body(b): Body<SetClock>,
) -> Result<Json<Value>, Problem> {
    s.clock.set(b.today);
    let report = passes::run_all(&s, b.today).await?;
    crate::purge_voice_evidence(&s).await?;
    Ok(Json(
        json!({ "today": telco_core::period::iso(b.today), "kind": "test", "passes": report }),
    ))
}
