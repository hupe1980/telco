//! The handovers to the system that issues the invoices: the Desk's list, and the receipt
//! of a compensation for contractd.
use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use telco_service::compensation::CompensationReceipt;
use telco_service::page::Page;
use telco_service::problem::Problem;

use super::{AppState, Id, Params};
use crate::handoff::{self, View};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct After {
    after: Option<i64>,
}

/// The open handovers.
#[derive(Serialize)]
pub(super) struct Open {
    #[serde(flatten)]
    page: Page<View>,
    /// Whether a system to send them to is configured.
    connected: bool,
}

/// A page of handovers that are not accepted, the oldest first.
pub(super) async fn open(
    State(s): State<AppState>,
    Params(q): Params<After>,
) -> Result<Json<Open>, Problem> {
    let after = q.after.unwrap_or(0);
    if after < 0 {
        return Err(Problem::invalid(
            "request.invalid",
            "Ungültiger Listencursor.",
        ));
    }
    Ok(Json(Open {
        page: handoff::open(&s.pool, after).await?,
        connected: s.receiver.is_some(),
    }))
}

/// The handover of one closed month.
pub(super) async fn of_bill(State(s): State<AppState>, Id(id): Id) -> Result<Json<View>, Problem> {
    Ok(Json(handoff::of_bill(&s.pool, id).await?))
}

/// Sends a handover again now, with everything that waits.
pub(super) async fn retry(State(s): State<AppState>, Id(id): Id) -> Result<Json<View>, Problem> {
    handoff::requeue(&s.pool, id).await?;
    crate::passes::hand_over(&s, s.today()).await?;
    Ok(Json(handoff::one(&s.pool, id).await?))
}

/// The receipt of a compensation the account system has accepted.
pub(super) async fn compensation(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Json<CompensationReceipt>, Problem> {
    Ok(Json(handoff::alone::receipt(&s.pool, id).await?))
}
