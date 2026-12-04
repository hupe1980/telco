//! `POST /customers/{id}/erasure` (an operator) and `POST /inbox` (another role's
//! `erasure@1`, signed with that sender's own secret).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use serde_json::{Value, json};
use telco_service::auth::Caller;
use telco_service::inbox::{self, Outcome as Taken};
use telco_service::problem::Problem;
use telco_service::{roles, webhook};

use super::{AppState, Body, Id};
use crate::erasure::{self, Command, Erasure, Incoming, Outcome};

/// Erases a customer whose contracts have all ended: 201 with the record, 200 with the
/// first one on a repeat, 409 `erasure.contract-active` while a contract runs.
pub async fn erase(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Id(id): Id,
    Body(cmd): Body<Command>,
) -> Result<(StatusCode, Json<Erasure>), Problem> {
    cmd.check()?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    match erasure::erase_in(&mut tx, s.today(), id, &cmd.reference, Some(&cmd.reference), &cmd.basis, &caller.name)
        .await?
    {
        Outcome::Erased { erasure, new } => {
            tx.commit().await?;
            let status = if new {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            Ok((status, Json(*erasure)))
        }
        Outcome::Running { expected_by } => Err(Problem::conflict(
            "erasure.contract-active",
            "Der Kunde hat noch einen laufenden Vertrag. Gelöscht werden kann erst, wenn alle Verträge beendet sind.",
        )
        .fix(format!(
            "Vertrag beenden lassen und ab {} erneut löschen.",
            telco_core::period::iso(expected_by)
        ))),
    }
}

/// Takes a signed event from a configured sender. An `erasure@1` (by `dataschema`) is
/// answered with a confirmation on the feed; anything else is taken and ignored.
pub async fn receive(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, Problem> {
    let now = webhook::now_unix();
    let header = |h: &'static str| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    // The sender is whoever's secret verifies the signature, never what the event says.
    let Some(sender) = s
        .inbox
        .iter()
        .find(|x| webhook::verify(&x.secrets, header, &body, now).is_ok())
    else {
        return Err(Problem::new(
            StatusCode::UNAUTHORIZED,
            "inbox.unauthenticated",
            "the signature verifies with no configured sender's secret",
        ));
    };
    let event = inbox::accept(&sender.secrets, &headers, &body, now)?;
    // Whatever this delivery causes continues the sender's chain.
    let mut tx = telco_service::provenance::Provenance::delivery(&event, &sender.name)
        .begin(&s.pool)
        .await?;
    if inbox::seen(&mut tx, &sender.name, &event).await? {
        return Ok(Json(json!({ "outcome": Taken::Duplicate })));
    }
    let mut answer = Value::Null;
    let taken = if event.dataschema == roles::ERASURE {
        let incoming: Incoming = serde_json::from_value(event.data.clone()).map_err(|_| {
            Problem::invalid("request.invalid", "the data is not an erasure@1 document")
        })?;
        incoming.check()?;
        answer = json!(erasure::receive(&mut tx, s.today(), &sender.name, &event, incoming).await?);
        Taken::Applied
    } else {
        Taken::Ignored
    };
    if !inbox::claim(&mut tx, &sender.name, &event, taken).await? {
        // Taken concurrently by another instance: its transaction holds the effect.
        return Ok(Json(json!({ "outcome": Taken::Duplicate })));
    }
    tx.commit().await?;
    let mut out = json!({ "outcome": taken });
    if !answer.is_null() {
        out["erasure"] = answer;
    }
    Ok(Json(out))
}
