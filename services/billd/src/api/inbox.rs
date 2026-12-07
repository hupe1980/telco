//! `POST /inbox`: contract facts arrive as signed `CloudEvents`.
//!
//! The body limit and Standard Webhooks signature check apply before dispatch.
//! Ordinary contract facts refresh the local projection in the inbox transaction.
//! A compensation approval reads the frozen award and posts to accounting before
//! committing its receipt. A retry uses the same case ID at accounting.
//! An unavailable source returns 503 so the sender can retry.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use telco_events::envelope::{CloudEvent, data_as};
use telco_events::subscription;
use telco_service::inbox::{self, Outcome};
use telco_service::problem::Problem;

use super::AppState;
use crate::projection::{self, Applied, ApplyError};
use crate::source::{Kind, Subject};

/// Who signs billd's inbox deliveries: contractd, with `TELCO_INBOX_SECRETS`.
const SENDER: &str = "contractd";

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
    // Whatever this delivery causes continues the sender's chain.
    let mut tx = telco_service::provenance::Provenance::delivery(&event, SENDER)
        .begin(&s.pool)
        .await?;
    if inbox::seen(&mut tx, SENDER, &event).await? {
        return Ok(Json(json!({ "outcome": Outcome::Duplicate })));
    }
    let wanted = telco_service::filter::Scope::of(super::CONSUMES).allows(event.ty());
    let outcome = match (wanted, target(&event)) {
        (true, subject)
            if matches!(
                event.ty(),
                subscription::APPOINTMENT_CREDIT_APPROVED | subscription::OUTAGE_CREDIT_APPROVED
            ) =>
        {
            issue_compensation(&s, &event, subject).await?;
            Outcome::Applied
        }
        (true, Some(subject)) => {
            if subject.kind == Kind::Subscription {
                crate::billing::lock_usage_accounts(&mut tx, std::iter::once(subject.id)).await?;
            }
            match projection::apply(&mut tx, &s.source, &subject, event.id()).await {
                Ok(Applied::Applied) => {
                    if subject.kind == Kind::Subscription
                        && event.ty() == telco_events::subscription::PLAN_CHANGED
                    {
                        crate::prepaid::reprice(&mut tx, &s.books, subject.id, s.today()).await?;
                    }
                    Outcome::Applied
                }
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
    if !inbox::claim(&mut tx, SENDER, &event, outcome).await? {
        // Taken concurrently by another instance: its transaction holds the effect.
        return Ok(Json(json!({ "outcome": Outcome::Duplicate })));
    }
    tx.commit().await?;
    Ok(Json(json!({ "outcome": outcome })))
}

/// contractd's erasure of a customer, an `erasure@1` under telco's own type (contractd
/// declares it; a test holds the two equal).
pub const CUSTOMER_ERASED: &str = "de.telco.customer.erased";

/// What an event is about. An erasure (`erasure@1`) never names the person in its
/// `subject`: the customer is its data's telco-scheme party; every other event names
/// its aggregate in `subject`.
fn target(event: &CloudEvent) -> Option<Subject> {
    if event.ty() == CUSTOMER_ERASED {
        let data: Value = event.data_as().ok()?;
        let party = &data["subject"];
        if party["kind"] != "party" || party["scheme"] != "telco" {
            return None;
        }
        let id = party["id"].as_str()?;
        return Subject::parse(&format!("customer/{id}"));
    }
    event.subject().and_then(Subject::parse)
}

/// An approval is a pointer. All financial facts come from the immutable source
/// record. If billing loses the acknowledgement, the same case posts once.
async fn issue_compensation(
    s: &AppState,
    event: &CloudEvent,
    subject: Option<Subject>,
) -> Result<(), Problem> {
    let invalid = || {
        Problem::invalid(
            "request.invalid",
            "Freigabe und Entschädigungsfall stimmen nicht überein.",
        )
    };
    let (subscription, case, collection, credits, refused) = if event.ty()
        == subscription::OUTAGE_CREDIT_APPROVED
    {
        if event.source() != s.hub.source_of(telco_events::sources::CONTRACTD) {
            return Err(invalid());
        }
        let approval: subscription::OutageCreditApproved = data_as(event).map_err(|_| invalid())?;
        (
            approval.id,
            approval.case_id,
            "outage-cases",
            "outage-credits",
            "outage.credit-refused",
        )
    } else {
        let approval: subscription::AppointmentCreditApproved =
            data_as(event).map_err(|_| invalid())?;
        (
            approval.id,
            approval.case_id,
            "appointment-cases",
            "appointment-credits",
            "appointment.credit-refused",
        )
    };
    if subject != Some(Subject::new(Kind::Subscription, subscription)) {
        return Err(invalid());
    }
    let unavailable = || {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "inbox.source-unavailable",
            "Freigabe derzeit nicht abrufbar.",
        )
    };
    let award = s
        .source
        .compensation_award(collection, case)
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(unavailable)?;
    if award.id != case || award.subscription != subscription {
        return Err(invalid());
    }
    let ledger_unavailable = || {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ledger.unavailable",
            "Die Entschädigung konnte noch nicht gebucht werden.",
        )
    };
    let ledger = s.ledger.as_ref().ok_or_else(ledger_unavailable)?;
    let confirmation = crate::ledger::send(ledger, credits, &award)
        .await
        .map_err(|err| {
            if err.transient {
                ledger_unavailable()
            } else {
                Problem::conflict(refused, "Die Buchhaltung hat die Freigabe abgelehnt. Bitte den ursprünglichen Buchungsbeleg prüfen.")
            }
        })?;
    if confirmation.status() != StatusCode::NO_CONTENT {
        return Err(ledger_unavailable());
    }
    Ok(())
}
