//! Undelivered accounting commands by intended booking date.
use axum::{
    Json,
    extract::{Path, State, rejection::PathRejection},
    http::header::{CACHE_CONTROL, HeaderName},
};
use serde::Serialize;
use telco_core::Period;
use telco_service::problem::Problem;

use super::AppState;

#[derive(Serialize)]
pub(super) struct CloseCheck {
    period: Period,
    pending: i64,
}

pub(super) async fn check(
    State(state): State<AppState>,
    month: Result<Path<Period>, PathRejection>,
) -> Result<([(HeaderName, &'static str); 1], Json<CloseCheck>), Problem> {
    let Path(period) = month.map_err(|_| {
        Problem::invalid(
            "request.invalid",
            "Buchungsmonat im Format JJJJ-MM angeben.",
        )
    })?;
    // Each date below also dates the draft sent to accounting. A usage month or
    // original invoice period can differ when a revision arrives late.
    let pending = sqlx::query_scalar(
        "SELECT
            (SELECT count(*) FROM booking_drafts
             WHERE state IN ('open','parked')
               AND (entry->>'date' IS NULL OR (entry->>'date')::date BETWEEN $1 AND $2))
          + (SELECT count(*) FROM prepaid_delivery d JOIN prepaid_ratings r ON r.id = d.rating
             WHERE d.posted_at IS NULL AND r.received_on BETWEEN $1 AND $2)
          + (SELECT count(*) FROM agent_proposals
             WHERE status = 'approved' AND action->>'kind' = 'credit'
               AND decided_on BETWEEN $1 AND $2)",
    )
    .bind(period.first_day())
    .bind(period.last_day())
    .fetch_one(&state.pool)
    .await?;
    Ok((
        [(CACHE_CONTROL, "private, no-store")],
        Json(CloseCheck { period, pending }),
    ))
}
