//! contractd's scheduled passes: renewal notices, renewals, and contract ends.
//!
//! Each pass runs in one transaction behind a transaction-level advisory lock, so a
//! second instance skips instead of waiting. Every change carries a dedup key, so a
//! re-run inserts nothing, and every condition is "due on or before today", so a missed
//! day is caught up. Today is the injected clock's date, passed in as a parameter.

use serde::Serialize;
use sqlx::PgPool;
use telco_core::contract;
use time::Date;
use uuid::Uuid;

use crate::store::{Change, Contract, Payload, record};
use telco_events::subscription;

const LOCK_RENEWALS: i64 = 0x7e1c_0001;
const LOCK_ENDINGS: i64 = 0x7e1c_0002;

/// What a pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Whether the lock was held by another instance.
    pub skipped: bool,
    /// Renewal notices emitted.
    pub notices: u32,
    /// Contracts recorded as renewed.
    pub renewed: u32,
    /// Contracts ended.
    pub ended: u32,
}

/// Runs the contract passes for `today`: renewal notices and renewals, then endings.
pub async fn run_all(pool: &PgPool, today: Date, lead_days: u16) -> Result<Report, sqlx::Error> {
    let a = renewals(pool, today, lead_days).await?;
    let b = endings(pool, today).await?;
    Ok(Report {
        skipped: a.skipped || b.skipped,
        notices: a.notices,
        renewed: a.renewed,
        ended: b.ended,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "one argument per column of the fact"
)]
fn pass_change(
    subject: String,
    kind: &'static str,
    today: Date,
    effective: Date,
    event: Payload,
    actor: &'static str,
    dedup: String,
) -> Change<'static> {
    Change {
        subject,
        kind,
        event,
        business_date: today,
        effective_on: Some(effective),
        actor,
        dedup: Some(dedup),
    }
}

/// Renewal notices due (§ 56 Abs. 3 S. 2 TKG) and renewals of initial terms that ended
/// without a termination.
pub async fn renewals(pool: &PgPool, today: Date, lead_days: u16) -> Result<Report, sqlx::Error> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(LOCK_RENEWALS)
        .fetch_one(&mut *tx)
        .await?;
    if !locked {
        return Ok(Report {
            skipped: true,
            ..Report::default()
        });
    }
    let contracts: Vec<Contract> = sqlx::query_as(
        "SELECT * FROM contracts
         WHERE state = 'effective' AND renews AND initial_months > 0 AND termination_received_on IS NULL
         ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut report = Report::default();
    for c in contracts {
        let terms = c.terms();
        let (Some(end), Some(last)) = (
            contract::initial_term_end(&terms),
            contract::last_day_to_cancel(&terms),
        ) else {
            continue;
        };
        if let Some(due) = contract::renewal_notice_due(&terms, lead_days)
            && today >= due
            && today <= last
        {
            let data = Payload::of(&telco_events::contract::RenewalNoticeDue {
                id: c.id,
                last_day_to_cancel: last,
                initial_term_end: end,
            });
            let dedup = format!("renewal-notice:{}:{}", c.id, telco_core::period::iso(end));
            if record(
                &mut tx,
                pass_change(
                    subject(c.id),
                    "renewal-notice-due",
                    today,
                    last,
                    data,
                    "pass:renewals",
                    dedup,
                ),
            )
            .await?
            {
                report.notices += 1;
            }
        }
        if today > end {
            let renewed_on = end.next_day().unwrap_or(end);
            let data = Payload::of(&telco_events::contract::Renewed {
                id: c.id,
                renewed_on,
                rule: telco_core::rules::TKG_56_3_RENEWED.id.to_owned(),
            });
            let dedup = format!("renewed:{}:{}", c.id, telco_core::period::iso(end));
            if record(
                &mut tx,
                pass_change(
                    subject(c.id),
                    "contract-renewed",
                    today,
                    renewed_on,
                    data,
                    "pass:renewals",
                    dedup,
                ),
            )
            .await?
            {
                report.renewed += 1;
            }
        }
    }
    tx.commit().await?;
    Ok(report)
}

fn subject(id: Uuid) -> String {
    format!("contract/{id}")
}

/// Ends contracts whose termination took effect, and non-renewing contracts whose initial
/// term is over; their subscriptions end with them.
pub async fn endings(pool: &PgPool, today: Date) -> Result<Report, sqlx::Error> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(LOCK_ENDINGS)
        .fetch_one(&mut *tx)
        .await?;
    if !locked {
        return Ok(Report {
            skipped: true,
            ..Report::default()
        });
    }
    let contracts: Vec<Contract> = sqlx::query_as(
        "SELECT * FROM contracts
         WHERE state = 'effective' AND (termination_effective_on < $1 OR (NOT renews AND initial_months > 0))
         ORDER BY id",
    )
    .bind(today)
    .fetch_all(&mut *tx)
    .await?;
    let mut report = Report::default();
    for c in contracts {
        let last_day = match c.termination_effective_on {
            Some(d) => d,
            None => match contract::initial_term_end(&c.terms()) {
                Some(end) => end,
                None => continue,
            },
        };
        if today <= last_day {
            continue;
        }
        sqlx::query("UPDATE contracts SET state = 'ended', ended_on = $2 WHERE id = $1 AND state = 'effective'")
            .bind(c.id)
            .bind(last_day)
            .execute(&mut *tx)
            .await?;
        let subs: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE subscriptions SET state = 'ended', ends_on = $2
             WHERE contract_id = $1 AND state IN ('active', 'restricted', 'terminating') RETURNING id",
        )
        .bind(c.id)
        .bind(last_day)
        .fetch_all(&mut *tx)
        .await?;
        let data = Payload::of(&telco_events::contract::Ended {
            id: c.id,
            ended_on: last_day,
        });
        if record(
            &mut tx,
            pass_change(
                subject(c.id),
                "contract-ended",
                today,
                last_day,
                data,
                "pass:endings",
                format!("ended:{}", c.id),
            ),
        )
        .await?
        {
            report.ended += 1;
        }
        for s in subs {
            let data = Payload::of(&subscription::Ended {
                id: s,
                state: "ended".into(),
            });
            record(
                &mut tx,
                pass_change(
                    format!("subscription/{s}"),
                    "subscription-ended",
                    today,
                    last_day,
                    data,
                    "pass:endings",
                    format!("ended:{s}"),
                ),
            )
            .await?;
        }
        let ended = crate::lifecycle::Product::Terminated;
        crate::lifecycle::product(&mut tx, today, c.id, ended, last_day, None).await?;
        // An erasure another role asked for while the contract ran completes now.
        crate::erasure::complete_pending(&mut tx, today, c.customer_id)
            .await
            .map_err(|p| sqlx::Error::Protocol(format!("erasure: {}", p.code())))?;
    }
    tx.commit().await?;
    Ok(report)
}
