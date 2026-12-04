//! Customer-confirmed resolution and monthly contact cohorts.
use crate::{
    AppState,
    api::{Body, Id, Params},
    problem::Problem,
};
use axum::{
    Extension, Json,
    extract::State,
    http::{StatusCode, header::CACHE_CONTROL},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};

use sqlx::PgConnection;
use telco_core::Period;
use telco_service::auth::{Caller, Role};
use uuid::Uuid;

fn missing() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "agent.contact-not-found",
        "Kontakt nicht gefunden.",
    )
}
fn scope(caller: &Caller, account: Uuid) -> Result<(), Problem> {
    if matches!(caller.role, Role::Customer(a) | Role::Proposer(a) if a != account) {
        return Err(missing());
    }
    Ok(())
}
pub(crate) async fn bind(conn: &mut PgConnection, id: Uuid, account: Uuid) -> Result<(), Problem> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM agent_contacts WHERE account=$1 AND id=$2 FOR UPDATE",
    )
    .bind(account)
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(missing)?;
    Ok(())
}
pub(crate) async fn handoff(
    conn: &mut PgConnection,
    id: Uuid,
    account: Uuid,
) -> Result<(), Problem> {
    bind(conn, id, account).await?;
    sqlx::query("UPDATE agent_contacts SET handed_off=true WHERE id=$1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}
pub(crate) async fn decided(
    conn: &mut PgConnection,
    id: Uuid,
    account: Uuid,
) -> Result<(), Problem> {
    bind(conn, id, account).await?;
    sqlx::query("UPDATE agent_contacts SET human_decision=true, handed_off=true WHERE id=$1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Account {
    account: Uuid,
}
pub(crate) async fn open(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(b): Body<Account>,
) -> Result<StatusCode, Problem> {
    scope(&c, b.account)?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("INSERT INTO agent_contacts(id,account,opened_on) SELECT $1,id,$3 FROM accounts WHERE id=$2 ON CONFLICT DO NOTHING")
    .bind(id).bind(b.account).bind(s.today()).execute(&mut *tx).await?;
    bind(&mut tx, id, b.account).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Outcome {
    Confirmed { account: Uuid, answer: Uuid },
    Handoff { account: Uuid },
    Reopened { account: Uuid },
}
pub(crate) async fn outcome(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(b): Body<Outcome>,
) -> Result<StatusCode, Problem> {
    let account = match b {
        Outcome::Confirmed { account, .. }
        | Outcome::Handoff { account }
        | Outcome::Reopened { account } => account,
    };
    scope(&c, account)?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    bind(&mut tx, id, account).await?;
    match b {
        Outcome::Confirmed { answer, .. } => {
            if c.role != Role::Customer(account) {
                return Err(Problem::new(
                    StatusCode::FORBIDDEN,
                    "agent.customer-confirmation",
                    "Nur der Kontoinhaber kann die Lösung bestätigen.",
                ));
            }
            let count = sqlx::query(
                "UPDATE agent_contacts SET confirmed_on=COALESCE(confirmed_on,$3),answer=$2
                 WHERE id=$1 AND (answer IS NULL OR answer=$2)
                   AND EXISTS (SELECT FROM agent_answers WHERE id=$2 AND contact_id=$1 AND account=$4)",
            )
            .bind(id)
            .bind(answer)
            .bind(s.today())
            .bind(account)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if count == 0 {
                return Err(Problem::invalid(
                    "agent.answer-mismatch",
                    "Die Antwort gehört nicht zu diesem Kontakt oder eine andere wurde bereits bestätigt.",
                ));
            }
        }
        Outcome::Handoff { .. } => handoff(&mut tx, id, account).await?,
        Outcome::Reopened { .. } => {
            let count = sqlx::query(
                "UPDATE agent_contacts SET reopened=true WHERE id=$1 AND confirmed_on IS NOT NULL",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if count == 0 {
                return Err(Problem::invalid(
                    "agent.contact-open",
                    "Der Kontakt ist noch offen.",
                ));
            }
        }
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Month {
    month: Option<Period>,
}
#[derive(Serialize, sqlx::FromRow)]
struct Counts {
    eligible: i64,
    handoffs: i64,
    human_decisions: i64,
    unresolved: i64,
    reopened: i64,
    confirmed_self_service: i64,
    awaiting_follow_up: i64,
}

#[derive(Serialize)]
struct Report {
    month: Period,
    follow_up_days: i32,
    self_service_percent: Option<i64>,
    #[serde(flatten)]
    counts: Counts,
}

pub(crate) async fn metrics(
    State(s): State<AppState>,
    Params(q): Params<Month>,
) -> Result<Response, Problem> {
    let today = s.today();
    let month = q.month.unwrap_or_else(|| Period::containing(today));
    let follow_up_days = 7;
    let counts = sqlx::query_as::<_, Counts>(
        "SELECT count(*) AS eligible,
           count(*) FILTER (WHERE handed_off) AS handoffs,
           count(*) FILTER (WHERE human_decision) AS human_decisions,
           count(*) FILTER (WHERE confirmed_on IS NULL OR reopened) AS unresolved,
           count(*) FILTER (WHERE reopened) AS reopened,
           count(*) FILTER (WHERE unassisted AND confirmed_on <= $3::date - $4::int) AS confirmed_self_service,
           count(*) FILTER (WHERE unassisted AND confirmed_on > $3::date - $4::int) AS awaiting_follow_up
         FROM (SELECT *, NOT (handed_off OR reopened OR human_decision) AS unassisted
               FROM agent_contacts WHERE opened_on BETWEEN $1 AND $2) AS cohort",
    )
    .bind(month.first_day())
    .bind(month.last_day())
    .bind(today)
    .bind(follow_up_days)
    .fetch_one(&s.pool)
    .await?;
    let report = Report {
        month,
        follow_up_days,
        self_service_percent: counts
            .confirmed_self_service
            .checked_mul(100)
            .and_then(|n| n.checked_div(counts.eligible)),
        counts,
    };
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(report)).into_response())
}
