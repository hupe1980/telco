//! Durable network decisions for enrolled, chargeable services. OSS applies revisions in
//! increasing order per account, preserving emergency access on every restriction.
use crate::App;
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    routing::{get, put},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use telco_service::{
    auth::Caller,
    extract::{Body, Id, Params},
    problem::Problem,
};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

pub(crate) fn router() -> Router<App> {
    Router::new()
        .route("/prepaid/proposals", get(queue))
        .route("/prepaid/proposals/{id}/ack", put(ack))
        .route("/prepaid/metrics", get(metrics))
        .route("/prepaid/wallets/{id}/disputes/{case_id}", put(dispute))
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Proposal {
    id: Uuid,
    account: Uuid,
    revision: i64,
    action: String,
    reason: String,
    status: String,
    scope: Vec<Uuid>,
    emergency_exempt: bool,
    last_confirmed_action: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    last_confirmed_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    ready_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    acknowledged_at: Option<OffsetDateTime>,
}

/// Caller holds this account's wallet lock through commit.
pub(crate) async fn reconcile(
    c: &mut PgConnection,
    account: Uuid,
    date: Date,
) -> Result<(), Problem> {
    let month = date.replace_day(1).unwrap_or(date);
    sqlx::query(
        "WITH decision AS (
            SELECT w.account,w.subscriptions AS scope,
              CASE WHEN w.shortfall_cents > 0 THEN 'shortfall'
                   WHEN w.available_cents = 0 THEN 'empty'
                   WHEN coalesce(m.spent_cents,0) >= coalesce(m.cap_cents,w.cap_cents) THEN 'cap'
                   ELSE 'cleared' END AS reason
            FROM prepaid_wallets w LEFT JOIN prepaid_months m ON m.account=w.account AND m.month=$2
            WHERE w.account=$1),
         current AS (SELECT * FROM prepaid_latest_proposals WHERE account=$1),
         refreshed AS (
            UPDATE prepaid_proposals p SET reason=d.reason, evaluated_on=$4
            FROM decision d,current old
            WHERE p.id=old.id AND old.scope=d.scope AND old.action='restrict' AND d.reason <> 'cleared'
              AND (old.reason <> d.reason OR (old.reason='cap' AND old.evaluated_on<$2)))
         INSERT INTO prepaid_proposals(id,account,revision,action,reason,scope,business_date,evaluated_on)
         SELECT $3,d.account,coalesce(p.revision,0)+1,
                CASE WHEN d.reason='cleared' THEN 'release' ELSE 'restrict' END,d.reason,d.scope,$4,$4
         FROM decision d LEFT JOIN prepaid_latest_proposals p USING(account)
         WHERE (p.id IS NULL AND d.reason <> 'cleared')
            OR (p.id IS NOT NULL AND (p.scope <> d.scope OR (p.action='release') <> (d.reason='cleared')))")
        .bind(account).bind(month).bind(Uuid::now_v7()).bind(date).execute(c).await?;
    Ok(())
}

pub(crate) async fn status(
    c: &mut PgConnection,
    account: Uuid,
) -> Result<Option<Proposal>, Problem> {
    Ok(
        sqlx::query_as("SELECT * FROM prepaid_proposal_status WHERE account=$1")
            .bind(account)
            .fetch_optional(c)
            .await?,
    )
}

async fn lock(c: &mut PgConnection, account: Uuid) -> Result<(), Problem> {
    sqlx::query("SELECT account FROM prepaid_wallets WHERE account=$1 FOR UPDATE")
        .bind(account)
        .fetch_optional(c)
        .await?
        .ok_or_else(crate::prepaid::missing)?;
    Ok(())
}

pub(crate) async fn refresh_wallet(
    c: &mut PgConnection,
    account: Uuid,
    date: Date,
) -> Result<(), Problem> {
    lock(c, account).await?;
    reconcile(c, account, date).await
}

/// Recheck cap decisions when the Berlin business month changes, even without new usage.
/// Each account has a separate transaction and is re-read under its normal write lock.
pub async fn rollover(s: &App) -> Result<(), Problem> {
    let date = s.today();
    let month = date.replace_day(1).unwrap_or(date);
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT account FROM prepaid_latest_proposals WHERE reason='cap' AND evaluated_on<$1",
    )
    .bind(month)
    .fetch_all(&s.pool)
    .await?;
    for account in accounts {
        let mut tx = telco_service::provenance::begin(&s.pool).await?;
        refresh_wallet(&mut tx, account, date).await?;
        tx.commit().await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    after: Option<Uuid>,
}

async fn queue(
    State(s): State<App>,
    Params(cursor): Params<Cursor>,
) -> Result<Json<Vec<Proposal>>, Problem> {
    rollover(&s).await?;
    Ok(Json(
        sqlx::query_as(
            "SELECT * FROM prepaid_proposal_status
        WHERE status IN ('pending','failed') AND ($1::uuid IS NULL OR account>$1)
        ORDER BY account LIMIT 100",
        )
        .bind(cursor.after)
        .fetch_all(&s.pool)
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Confirmed,
    Failed,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    outcome: Outcome,
}

async fn acknowledge(
    pool: &PgPool,
    date: Date,
    id: Uuid,
    outcome: Outcome,
    actor: &str,
) -> Result<Proposal, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let account: Uuid = sqlx::query_scalar("SELECT account FROM prepaid_proposals WHERE id=$1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Problem::not_found("Netzauftrag"))?;
    refresh_wallet(&mut tx, account, date).await?;
    let current = status(&mut tx, account)
        .await?
        .ok_or_else(|| Problem::not_found("Netzauftrag"))?;
    if current.id != id {
        tx.commit().await?;
        return Err(Problem::conflict(
            "prepaid.stale-proposal",
            "Für dieses Konto gilt ein neuerer Netzauftrag.",
        ));
    }
    let value = match outcome {
        Outcome::Confirmed => "confirmed",
        Outcome::Failed => "failed",
    };
    if current.status == "confirmed" && value == "failed" {
        return Err(Problem::conflict(
            "prepaid.confirmed-proposal",
            "Der Netzauftrag wurde bereits bestätigt.",
        ));
    }
    if current.status != value {
        sqlx::query(
            "UPDATE prepaid_proposals SET status=$2,acknowledged_at=clock_timestamp(),acknowledged_by=$3 WHERE id=$1",
        )
        .bind(id)
        .bind(value)
            .bind(actor)
        .execute(&mut *tx)
        .await?;
    }
    let result = status(&mut tx, account)
        .await?
        .ok_or_else(|| Problem::not_found("Netzauftrag"))?;
    tx.commit().await?;
    Ok(result)
}

async fn ack(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Id(id): Id,
    Body(a): Body<Ack>,
) -> Result<Json<Proposal>, Problem> {
    Ok(Json(
        acknowledge(&s.pool, s.today(), id, a.outcome, &caller.name).await?,
    ))
}

async fn dispute(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    path: Result<Path<(Uuid, Uuid)>, axum::extract::rejection::PathRejection>,
) -> Result<axum::http::StatusCode, Problem> {
    let Path((account, case_id)) = path.map_err(|_| Problem::not_found("Beschwerdefall"))?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    lock(&mut tx, account).await?;
    sqlx::query(
        "INSERT INTO prepaid_disputes(account,case_id,opened_on,actor) VALUES($1,$2,$3,$4)
        ON CONFLICT(case_id) DO NOTHING",
    )
    .bind(account)
    .bind(case_id)
    .bind(s.today())
    .bind(caller.name)
    .execute(&mut *tx)
    .await?;
    let owner: Uuid = sqlx::query_scalar("SELECT account FROM prepaid_disputes WHERE case_id=$1")
        .bind(case_id)
        .fetch_one(&mut *tx)
        .await?;
    if owner != account {
        return Err(Problem::conflict(
            "prepaid.dispute-conflict",
            "Der Fall ist bereits einem anderen Konto zugeordnet.",
        ));
    }
    tx.commit().await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Period {
    #[serde(default, with = "telco_core::period::opt_date_str")]
    month: Option<time::Date>,
}

async fn metrics(
    State(s): State<App>,
    Params(period): Params<Period>,
) -> Result<Json<serde_json::Value>, Problem> {
    let month = period
        .month
        .unwrap_or_else(|| s.today().replace_day(1).unwrap_or_else(|_| s.today()));
    if month.day() != 1 || month > s.today() {
        return Err(Problem::invalid(
            "prepaid.invalid-month",
            "Monat als ersten Kalendertag eines begonnenen Monats angeben.",
        ));
    }
    let data:serde_json::Value=sqlx::query_scalar(
        "WITH span AS (SELECT $1::date AS start, ($1::date+interval '1 month')::date AS stop),
          cases AS (SELECT count(*) AS n FROM prepaid_disputes,span WHERE opened_on>=start AND opened_on<stop),
          wallets AS (SELECT count(*) AS n FROM prepaid_wallets,span WHERE enrolled_on<stop),
          latency AS (SELECT percentile_disc(0.95) WITHIN GROUP (ORDER BY extract(epoch FROM acknowledged_at-ready_at)) AS seconds
                      FROM prepaid_proposals,span WHERE status='confirmed' AND business_date>=start AND business_date<stop),
          backlog AS (SELECT count(*) FILTER(WHERE status='pending') AS pending,count(*) FILTER(WHERE status='failed') AS failed,
                     extract(epoch FROM clock_timestamp()-min(ready_at) FILTER(WHERE status<>'confirmed')) AS oldest
                     FROM prepaid_latest_proposals),
          exposure AS (SELECT coalesce(sum(exposure_cents),0) AS cents, count(*) AS updates,
                        percentile_disc(0.95) WITHIN GROUP(ORDER BY extract(epoch FROM recorded_at-received_at)) AS processing FROM prepaid_movements,span
                       WHERE kind='charge' AND business_date>=start AND business_date<stop)
         SELECT jsonb_build_object('month',start,'pending',pending,'failed',failed,'oldest_unconfirmed_seconds',oldest,
           'p95_decision_seconds',processing,'rated_updates',updates,'p95_ack_seconds',seconds,'disputes',cases.n,'active_wallets',wallets.n,
           'disputes_per_1000', round(1000.0*cases.n/nullif(wallets.n,0),2),'exposure_cents',cents)
         FROM span,cases,wallets,latency,backlog,exposure")
        .bind(month).fetch_one(&s.pool).await?;
    Ok(Json(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use telco_service::{clock::TestClock, testing::database};
    use time::macros::date;

    async fn verify_dispute_rate(app: &App, account: Uuid) {
        let case_id = Uuid::now_v7();
        for _ in 0..2 {
            dispute(
                State(app.clone()),
                Extension(Caller::development()),
                Ok(Path((account, case_id))),
            )
            .await
            .unwrap();
        }
        let report = metrics(State(app.clone()), Params(Period { month: None }))
            .await
            .unwrap()
            .0;
        assert_eq!(report["disputes"], 1);
        assert_eq!(report["active_wallets"], 1);
        assert_eq!(report["disputes_per_1000"].as_f64(), Some(1000.0));
        assert!(report["p95_ack_seconds"].is_number());
    }

    #[tokio::test]
    async fn durable_proposal_retry_rollover_and_monthly_disputes() {
        let Some(db) = database().await else { return };
        let (owner, pool) = db.service(&crate::SCHEMA).await;
        let journal_id = "prepaid-control";
        crate::ledger::setup(&db.url("accountingd_owner"), "accountingd_app", journal_id)
            .await
            .unwrap();
        let clock = Arc::new(TestClock::new(date!(2026 - 11 - 30)));
        let app = App {
            datev: None,
            close_peer: None,
            pool: pool.clone(),
            journal: Arc::new(
                crate::ledger::open(&db.url("accountingd_app"), journal_id)
                    .await
                    .unwrap(),
            ),
            iban: String::new(),
            clock,
        };
        let account = Uuid::now_v7();
        let subscription = Uuid::now_v7();
        let mut tx = telco_service::provenance::begin(&pool).await.unwrap();
        sqlx::query("INSERT INTO prepaid_wallets(account,subscriptions,rf,enrolled_on,enrollment,cap_cents,available_cents)
          VALUES ($1,ARRAY[$2::uuid],'rf-test',$3,'{}',500,1500)").bind(account).bind(subscription).bind(app.today()).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO prepaid_months(account,month,cap_cents,spent_cents) VALUES($1,'2026-11-01',500,500)").bind(account).execute(&mut *tx).await.unwrap();
        reconcile(&mut tx, account, app.today()).await.unwrap();
        reconcile(&mut tx, account, app.today()).await.unwrap();
        tx.commit().await.unwrap();

        let outstanding = || queue(State(app.clone()), Params(Cursor { after: None }));
        let mut commands = outstanding().await.unwrap().0;
        assert_eq!(commands.len(), 1);
        let command = commands.remove(0);
        assert_eq!(command.scope, vec![subscription]);
        assert!(command.emergency_exempt);
        assert_eq!(
            (command.action.as_str(), command.reason.as_str()),
            ("restrict", "cap")
        );
        acknowledge(&pool, app.today(), command.id, Outcome::Failed, "oss")
            .await
            .unwrap();
        let retry = outstanding().await.unwrap().0.remove(0);
        assert_eq!(retry.id, command.id);
        assert_eq!(retry.status, "failed");
        let confirmed = acknowledge(&pool, app.today(), command.id, Outcome::Confirmed, "oss")
            .await
            .unwrap();
        assert_eq!(confirmed.last_confirmed_action.as_deref(), Some("restrict"));
        let repeated = acknowledge(&pool, app.today(), command.id, Outcome::Confirmed, "oss")
            .await
            .unwrap();
        assert_eq!(confirmed.acknowledged_at, repeated.acknowledged_at);
        assert!(outstanding().await.unwrap().0.is_empty());

        verify_dispute_rate(&app, account).await;

        assert!(app.clock.set(date!(2026 - 12 - 01)));
        let stale = acknowledge(&pool, app.today(), command.id, Outcome::Failed, "oss")
            .await
            .err()
            .unwrap();
        assert_eq!(stale.code(), "prepaid.stale-proposal");
        let release = outstanding().await.unwrap().0.remove(0);
        assert_eq!(release.action, "release");
        assert_eq!(release.last_confirmed_at, confirmed.acknowledged_at);
        assert_eq!(release.acknowledged_at, None);
        assert_eq!(release.last_confirmed_action.as_deref(), Some("restrict"));
        assert_eq!(release.revision, command.revision + 1);
        let mut tx = telco_service::provenance::begin(&pool).await.unwrap();
        lock(&mut tx, account).await.unwrap();
        sqlx::query("UPDATE prepaid_wallets SET available_cents=0 WHERE account=$1")
            .bind(account)
            .execute(&mut *tx)
            .await
            .unwrap();
        reconcile(&mut tx, account, app.today()).await.unwrap();
        tx.commit().await.unwrap();
        let stale = acknowledge(&pool, app.today(), release.id, Outcome::Confirmed, "oss")
            .await
            .err()
            .unwrap();
        assert_eq!(stale.code(), "prepaid.stale-proposal");
        let latest = outstanding().await.unwrap().0.remove(0);
        assert_eq!(latest.reason, "empty");
        assert_eq!(latest.last_confirmed_action.as_deref(), Some("restrict"));
        drop(app);
        owner.close().await;
        pool.close().await;
        db.drop().await;
    }
}
