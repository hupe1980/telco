//! billd's scheduled passes: closing every due month, taking over what prepaid balances
//! paid, and sending the handovers.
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
const LOCK_HANDOFF: i64 = 0x7e1c_0014;

/// What a pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Whether the lock was held by another instance.
    pub skipped: bool,
    /// Months closed.
    pub sealed: u32,
    /// Months that wait.
    pub held: u32,
    /// Handovers the account system accepted, not counting recipients.
    pub handed_over: u32,
    /// Handovers it refused.
    pub refused: u32,
}

/// Runs billd's passes for `today`.
pub async fn run_all(state: &crate::AppState, today: Date) -> Result<Report, Problem> {
    // Before the first month of an account closes, the receiver must know who it is for.
    crate::handoff::holder::state(&mut *state.pool.acquire().await?, today, None).await?;
    let c = seal(state, today).await?;
    if let (Some(chargingd), Some(receiver)) = (&state.chargingd, &state.receiver) {
        crate::handoff::payments::receive(&state.pool, receiver, today).await?;
        crate::prepaid::deliver(&state.pool, chargingd).await?;
    }
    if let Some(chargingd) = &state.chargingd {
        let source = &state.hub.source;
        crate::prepaid::settle(&state.pool, &state.books, source, chargingd, today).await?;
    }
    let h = hand_over(state, today).await?;
    Ok(Report {
        skipped: c.skipped || h.skipped,
        sealed: c.sealed,
        held: c.held,
        handed_over: h.handed_over,
        refused: h.refused,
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

/// Sends the waiting handovers now when a new balance's payment reference is among them: the
/// customer may transfer as soon as the balance shows its reference, not at the next pass.
pub async fn hand_over_references(state: &crate::AppState) -> Result<(), Problem> {
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM handoffs WHERE kind = 'reference' AND state = 'waiting' AND attempts = 0)",
    )
    .fetch_one(&state.pool)
    .await?;
    if waiting {
        hand_over(state, state.today()).await?;
    }
    Ok(())
}

/// Sends the waiting handovers.
pub(crate) async fn hand_over(state: &crate::AppState, today: Date) -> Result<Report, Problem> {
    let Some(receiver) = &state.receiver else {
        return Ok(Report::default());
    };
    let Some(lock) = session_lock(&state.pool, LOCK_HANDOFF).await? else {
        return Ok(Report {
            skipped: true,
            ..Report::default()
        });
    };
    let outcome = crate::handoff::deliver(&state.pool, receiver, today).await;
    release(lock, LOCK_HANDOFF).await?;
    let done = outcome?;
    Ok(Report {
        handed_over: done.accepted,
        refused: done.refused,
        ..Report::default()
    })
}

/// Closes every due month of every billing account, in order, one transaction each.
async fn seal(state: &crate::AppState, today: Date) -> Result<Report, Problem> {
    let (pool, books, source) = (&state.pool, &state.books, &state.hub.source);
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
            match crate::billing::seal(pool, books, source, account, period, today).await {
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
