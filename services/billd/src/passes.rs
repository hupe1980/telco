//! billd's scheduled passes: sealing every due month, then posting booking drafts.
//!
//! Each pass holds a session-level advisory lock, so a second instance skips instead of
//! waiting. Sealing is idempotent per account and month; every condition is "due on or
//! before today", so a missed day is caught up.

use serde::Serialize;
use sqlx::PgPool;
use time::Date;
use uuid::Uuid;

use telco_service::problem::Problem;

const LOCK_SEAL: i64 = 0x7e1c_0003;
const LOCK_POSTING: i64 = 0x7e1c_0004;

/// What a pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Whether the lock was held by another instance.
    pub skipped: bool,
    /// Bills sealed.
    pub sealed: u32,
    /// Bills held (composition refused).
    pub held: u32,
    /// Booking drafts posted.
    pub posted: u32,
    /// Booking drafts parked (refused by the ledger).
    pub parked: u32,
}

/// Runs billd's passes for `today`: sealing, then posting.
pub async fn run_all(state: &crate::AppState, today: Date) -> Result<Report, Problem> {
    let c = seal(&state.pool, &state.books, &state.issuer, today).await?;
    let d = match &state.ledger {
        Some(l) => post(&state.pool, l).await?,
        None => Report::default(),
    };
    Ok(Report {
        skipped: c.skipped || d.skipped,
        sealed: c.sealed,
        held: c.held,
        posted: d.posted,
        parked: d.parked,
    })
}

/// A session-level advisory lock for passes that run many transactions: held on one
/// connection until released, so a second instance skips.
async fn session_lock(
    pool: &PgPool,
    key: i64,
) -> Result<Option<sqlx::pool::PoolConnection<sqlx::Postgres>>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(key)
        .fetch_one(&mut *conn)
        .await?;
    Ok(locked.then_some(conn))
}

async fn release(
    mut conn: sqlx::pool::PoolConnection<sqlx::Postgres>,
    key: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(key)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Seals every due month of every billing account, in order, one transaction each.
pub async fn seal(
    pool: &PgPool,
    books: &crate::books::Registry,
    issuer: &telco_core::document::Issuer,
    today: Date,
) -> Result<Report, Problem> {
    let Some(lock) = session_lock(pool, LOCK_SEAL).await? else {
        return Ok(Report {
            skipped: true,
            ..Report::default()
        });
    };
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT c.billing_account_id FROM contracts c
         JOIN subscriptions s ON s.contract_id = c.id
         WHERE s.active_from IS NOT NULL AND s.active_from <= $1 ORDER BY 1",
    )
    .bind(today)
    .fetch_all(pool)
    .await?;
    let mut report = Report::default();
    let mut outcome = Ok(());
    'accounts: for account in accounts {
        for period in crate::billing::due_periods(pool, account, today).await? {
            match crate::billing::seal(pool, books, issuer, account, period, today).await {
                Ok(crate::billing::Sealed::Bill { last, .. }) => {
                    report.sealed += 1;
                    if last {
                        continue 'accounts;
                    }
                }
                Ok(crate::billing::Sealed::Held(_)) => {
                    report.held += 1;
                    continue 'accounts;
                }
                Ok(crate::billing::Sealed::AfterFinal) => continue 'accounts,
                Ok(_) => {}
                Err(e) => {
                    outcome = Err(e);
                    break 'accounts;
                }
            }
        }
    }
    release(lock, LOCK_SEAL).await?;
    outcome.map(|()| report)
}

/// Books open drafts into the ledger: idempotently by document number, parking refusals.
pub async fn post(pool: &PgPool, ledger: &crate::ledger::Handle) -> Result<Report, Problem> {
    let Some(lock) = session_lock(pool, LOCK_POSTING).await? else {
        return Ok(Report {
            skipped: true,
            ..Report::default()
        });
    };
    let drafts: Vec<(Uuid, serde_json::Value, Uuid, Uuid, Option<Uuid>, String)> =
        sqlx::query_as("SELECT d.id,d.entry,b.id,b.billing_account_id,b.cites,b.gross::text FROM booking_drafts d JOIN bills b ON b.id=d.bill_id WHERE d.state = 'open' ORDER BY d.created_on,d.id LIMIT 500")
            .fetch_all(pool)
            .await?;
    let mut report = Report::default();
    for (id, entry, bill, account, cites, gross) in drafts {
        let parsed: Result<crate::ledger::Draft, _> = serde_json::from_value(entry);
        let result = match parsed {
            Ok(d) => {
                crate::ledger::post(
                    ledger,
                    &crate::ledger::Booking {
                        bill,
                        account,
                        cites,
                        gross,
                        draft: d,
                    },
                )
                .await
            }
            Err(e) => Err(crate::ledger::PostError {
                transient: false,
                message: e.to_string(),
            }),
        };
        match result {
            Ok(()) => {
                sqlx::query("UPDATE booking_drafts SET state = 'posted', attempts = attempts + 1, reason = NULL WHERE id = $1")
                    .bind(id)
                    .execute(pool)
                    .await?;
                report.posted += 1;
            }
            Err(e) if e.transient => {
                sqlx::query(
                    "UPDATE booking_drafts SET attempts = attempts + 1, reason = $2 WHERE id = $1",
                )
                .bind(id)
                .bind(&e.message)
                .execute(pool)
                .await?;
            }
            Err(e) => {
                sqlx::query("UPDATE booking_drafts SET state = 'parked', attempts = attempts + 1, reason = $2 WHERE id = $1")
                    .bind(id)
                    .bind(&e.message)
                    .execute(pool)
                    .await?;
                report.parked += 1;
            }
        }
    }
    release(lock, LOCK_POSTING).await?;
    Ok(report)
}
