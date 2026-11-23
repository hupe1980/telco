//! `POST /inbox`: contract facts arrive as signed `CloudEvents`.
//!
//! The body limit applies first (the router), then the Standard Webhooks signature, then
//! one transaction: take the event id once, read the subject's current state from the
//! source and replace the projection. A redelivery answers `duplicate` and changes
//! nothing; a source that cannot answer makes the delivery fail with 503, so the sender
//! retries; a subject the source no longer knows is recorded as `gone`.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use telco_service::inbox::{self, Outcome};
use telco_service::problem::Problem;

use super::AppState;
use crate::projection::{self, Applied, ApplyError};
use crate::source::Subject;

pub async fn receive(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, Problem> {
    let event = inbox::accept(
        &s.inbox_secrets,
        &headers,
        &body,
        telco_service::webhook::now_unix(),
    )?;
    let mut tx = s.pool.begin().await?;
    if inbox::seen(&mut tx, &event).await? {
        return Ok(Json(json!({ "outcome": Outcome::Duplicate })));
    }
    let wanted = super::CONSUMES
        .iter()
        .any(|p| telco_events::matches(p, &event.kind));
    let outcome = match (wanted, Subject::parse(&event.subject)) {
        (true, Some(subject)) => {
            match projection::apply(&mut tx, &s.source, &subject, event.id).await {
                Ok(Applied::Applied) => Outcome::Applied,
                Ok(Applied::Gone) => Outcome::Gone,
                Err(ApplyError::Unavailable(why)) => {
                    tracing::warn!(reason = why.0, "inbox: source unavailable");
                    return Err(Problem::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "inbox.source-unavailable",
                        "the source cannot be read now; deliver again later",
                    ));
                }
                Err(ApplyError::Database(e)) => return Err(e.into()),
            }
        }
        _ => Outcome::Ignored,
    };
    if !inbox::claim(&mut tx, &event, outcome).await? {
        // Taken concurrently by another instance: its transaction holds the effect.
        return Ok(Json(json!({ "outcome": Outcome::Duplicate })));
    }
    tx.commit().await?;
    Ok(Json(json!({ "outcome": outcome })))
}
