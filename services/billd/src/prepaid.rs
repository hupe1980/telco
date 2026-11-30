//! Cumulative usage rating and durable delivery to the prepaid ledger.
use axum::{
    Json,
    extract::State,
    http::{StatusCode, header::CACHE_CONTROL},
    response::IntoResponse,
};
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use telco_core::{Period, period::iso};
use time::Date;
use uuid::Uuid;

use crate::{
    AppState,
    api::{Body, Id},
    books::Registry,
    ledger,
    problem::Problem,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enrollment {
    account: Uuid,
    subscriptions: Vec<Uuid>,
    cap_cents: i64,
}

pub(crate) async fn enroll(
    State(state): State<AppState>,
    Body(mut request): Body<Enrollment>,
) -> Result<StatusCode, Problem> {
    request.subscriptions.sort_unstable();
    if request.subscriptions.is_empty()
        || request.subscriptions.len() > 100
        || request
            .subscriptions
            .windows(2)
            .any(|pair| pair[0] == pair[1])
        || request.cap_cents < 0
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Ein bis hundert unterschiedliche Anschlüsse und ein nichtnegatives Limit sind erforderlich.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let known = sqlx::query_scalar::<_, Uuid>("SELECT id FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(request.account)
        .fetch_optional(&mut *tx)
        .await?;
    if known.is_none() {
        return Err(Problem::not_found("Abrechnungskonto"));
    }
    let old: Option<(Vec<Uuid>, i64)> =
        sqlx::query_as("SELECT subscriptions,cap_cents FROM prepaid_enrollments WHERE account=$1")
            .bind(request.account)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((subs, cap)) = old {
        if subs == request.subscriptions && cap == request.cap_cents {
            return Ok(StatusCode::ACCEPTED);
        }
        return Err(Problem::conflict(
            "prepaid.conflict",
            "Für dieses Konto besteht eine andere Prepaid-Vereinbarung.",
        ));
    }
    let today = state.today();
    let month = Period::containing(today).first_day();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM subscriptions s JOIN contracts c ON c.id=s.contract_id
         WHERE c.billing_account_id=$1 AND s.id=ANY($2) AND s.state <> 'voided'
           AND s.active_from <= $3 AND (s.ends_on IS NULL OR s.ends_on >= $3)
           AND NOT EXISTS(SELECT FROM usage u WHERE u.subscription_id=s.id AND u.used_on >= $4)
           AND NOT EXISTS(SELECT FROM bills b WHERE b.billing_account_id=$1 AND
                 (b.kind='final' OR (b.kind='invoice' AND b.period>$4)))",
    )
    .bind(request.account)
    .bind(&request.subscriptions)
    .bind(today)
    .bind(month)
    .fetch_one(&mut *tx)
    .await?;
    if usize::try_from(count).ok() != Some(request.subscriptions.len()) {
        return Err(Problem::conflict(
            "prepaid.ineligible",
            "Prepaid erfordert eigene aktive Anschlüsse ohne erfassten Verbrauch ab diesem Monat.",
        ));
    }
    sqlx::query("INSERT INTO prepaid_enrollments VALUES ($1,$2,$3,$4)")
        .bind(request.account)
        .bind(&request.subscriptions)
        .bind(request.cap_cents)
        .bind(today)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO prepaid_subscriptions SELECT unnest($1::uuid[]),$2,$3")
        .bind(&request.subscriptions)
        .bind(request.account)
        .bind(month)
        .execute(&mut *tx)
        .await?;
    let body = json!({"account":request.account,"subscriptions":request.subscriptions,
        "cap_cents":request.cap_cents,"date":iso(today)});
    sqlx::query("INSERT INTO prepaid_delivery(account,body) VALUES ($1,$2)")
        .bind(request.account)
        .bind(body)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::ACCEPTED)
}

pub(crate) async fn observe(
    conn: &mut PgConnection,
    books: &Registry,
    sub: Uuid,
    month: Period,
    today: Date,
) -> Result<(), Problem> {
    let account: Option<Uuid> = sqlx::query_scalar(
        "SELECT account FROM prepaid_subscriptions WHERE subscription=$1 AND first_month <= $2",
    )
    .bind(sub)
    .bind(month.first_day())
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(account) = account {
        rate(conn, books, account, sub, month, today).await?;
    }
    Ok(())
}

async fn rate(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    sub: Uuid,
    month: Period,
    today: Date,
) -> Result<(), Problem> {
    if crate::online::owned(conn, sub, month).await? {
        return Ok(());
    }
    let (composition, facts) =
        crate::billing::composed_for(conn, books, account, month.next(), Some(sub)).await?;
    let Some(last_date) = facts.usage.iter().map(|u| u.record.date).max() else {
        return Ok(());
    };
    if last_date > today {
        return Err(Problem::invalid(
            "prepaid.future",
            "Das Nutzungsdatum liegt in der Zukunft.",
        ));
    }
    let composition = composition?;
    let total = composition.totals.gross;

    let cents = total
        .checked_mul(100.into())
        .and_then(|v| v.to_i64())
        .filter(|c| *c >= 0)
        .ok_or_else(|| {
            Problem::invalid(
                "prepaid.amount",
                "Betrag außerhalb des zulässigen Bereichs.",
            )
        })?;
    // Store each input once. The hash identifies the exact cumulative set in rating order,
    // including free records that leave both the payable lines and gross total unchanged.
    let fingerprint = crate::billing::sha256_hex(&json!(facts.usage));
    let proof = json!({"books":facts.books,"subscriptions":facts.subscriptions,
        "usage_sha256":fingerprint,"totals":composition.totals});
    let previous: Option<(i64,bool)> = sqlx::query_as(
        "SELECT revision,evidence=$3 FROM prepaid_ratings WHERE subscription=$1 AND month=$2 ORDER BY revision DESC LIMIT 1")
        .bind(sub).bind(month.first_day()).bind(&proof).fetch_optional(&mut *conn).await?;
    if previous.is_some_and(|(_, same)| same) {
        return Ok(());
    }
    let revision = previous.map_or(1, |(r, _)| r + 1);
    let fresh: Vec<Value> = sqlx::query_scalar(
        "UPDATE usage SET prepaid_revision=$4 WHERE subscription_id=$1 AND used_on BETWEEN $2 AND $3
           AND prepaid_revision IS NULL RETURNING jsonb_build_object('subscription',subscription_id,
           'record',jsonb_build_object('id',usage_id,'kind',kind,'date',used_on,'quantity',quantity))")
        .bind(sub).bind(month.first_day()).bind(month.last_day()).bind(revision).fetch_all(&mut *conn).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO prepaid_ratings(id,subscription,month,revision,rated_cents,evidence,new_usage,received_on,last_service_date)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(id).bind(sub).bind(month.first_day()).bind(revision).bind(cents).bind(proof)
        .bind(json!(fresh)).bind(today).bind(last_date).execute(&mut *conn).await?;
    let body = json!({"account":account,"subscription":sub,"month":iso(month.first_day()),"revision":revision,"rated_cents":cents,"evidence":id,"date":iso(today)});
    sqlx::query("INSERT INTO prepaid_delivery(account,rating,body) VALUES ($1,$2,$3)")
        .bind(account)
        .bind(id)
        .bind(body)
        .execute(conn)
        .await?;
    Ok(())
}

/// Reprice measured months when the signed contract feed changes a dated plan.
/// Earlier wallet receipts and sealed invoices retain their original evidence.
pub(crate) async fn reprice(
    conn: &mut PgConnection,
    books: &Registry,
    sub: Uuid,
    today: Date,
) -> Result<(), Problem> {
    let months: Vec<(Uuid,Date)> = sqlx::query_as(
        "SELECT DISTINCT p.account,r.month FROM prepaid_subscriptions p JOIN prepaid_ratings r ON r.subscription=p.subscription
         WHERE p.subscription=$1 ORDER BY r.month")
        .bind(sub).fetch_all(&mut *conn).await?;
    for (account, month) in months {
        rate(conn, books, account, sub, Period::containing(month), today).await?;
    }
    Ok(())
}

/// Check the last revision against the final tariff facts under the same account lock.
pub(crate) async fn reconcile(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    month: Period,
    today: Date,
) -> Result<bool, Problem> {
    let subs:Vec<Uuid> = sqlx::query_scalar("SELECT subscription FROM prepaid_subscriptions WHERE account=$1 AND first_month <= $2 ORDER BY subscription")
        .bind(account).bind(month.first_day()).fetch_all(&mut *conn).await?;
    for sub in subs {
        rate(conn, books, account, sub, month, today).await?;
    }
    Ok(sqlx::query_scalar("SELECT NOT EXISTS(SELECT FROM prepaid_delivery d JOIN prepaid_ratings r ON d.rating=r.id WHERE d.account=$1 AND r.month=$2 AND d.posted_at IS NULL)")
        .bind(account).bind(month.first_day()).fetch_one(conn).await?)
}

/// Send in account order. A timeout replays the same settlement identity.
/// Failed accounts back off independently, leaving other accounts runnable.
pub async fn deliver(pool: &PgPool, ledger: &ledger::Handle) -> Result<(), Problem> {
    for _ in 0..128 {
        let mut tx = pool.begin().await?;
        let item:Option<(i64,Option<Uuid>,Value)> = sqlx::query_as(
            "SELECT sequence,rating,body FROM prepaid_delivery d WHERE posted_at IS NULL AND next_attempt<=clock_timestamp()
             AND NOT EXISTS(SELECT FROM prepaid_delivery p WHERE p.account=d.account AND p.sequence<d.sequence AND p.posted_at IS NULL)
             ORDER BY sequence LIMIT 1 FOR UPDATE SKIP LOCKED")
            .fetch_optional(&mut *tx).await?;
        let Some((sequence, rating, body)) = item else {
            break;
        };
        let path = if rating.is_some() {
            "prepaid/charges"
        } else {
            "prepaid/wallets"
        };
        let response = match ledger::send(ledger, path, &body).await {
            Ok(response) => response
                .json::<Value>()
                .await
                .map_err(|_| "Ungültiger Buchungsbeleg.".to_string()),
            Err(error) => Err(error.message),
        };
        let (receipt, error) = match response {
            Ok(receipt) if rating.is_none() && receipt["account"] == body["account"] => {
                (Some(receipt), None)
            }
            Ok(receipt)
                if rating.is_some()
                    && receipt["funded_cents"]
                        .as_i64()
                        .zip(receipt["absorbed_cents"].as_i64())
                        .is_some_and(|(a, b)| {
                            a >= 0 && b >= 0 && a.checked_add(b) == body["rated_cents"].as_i64()
                        }) =>
            {
                (Some(receipt), None)
            }
            Ok(_) => (
                None,
                Some("Der Beleg stimmt nicht mit der Bewertung überein.".to_owned()),
            ),
            Err(error) => (None, Some(error)),
        };
        sqlx::query("UPDATE prepaid_delivery SET posted_at=CASE WHEN $2::text IS NULL THEN clock_timestamp() END,
                receipt=$3,attempts=attempts+1,error=$2,next_attempt=clock_timestamp()+ make_interval(secs=>least(60,1+attempts*2))
                WHERE sequence=$1")
            .bind(sequence).bind(error).bind(receipt).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

pub(crate) async fn evidence(
    State(state): State<AppState>,
    Id(id): Id,
) -> Result<impl IntoResponse, Problem> {
    let row: Value = sqlx::query_scalar("SELECT (to_jsonb(r)-'new_usage') || jsonb_build_object(
        'evidence', r.evidence || jsonb_build_object('usage',(
           SELECT jsonb_agg(u ORDER BY u->'record'->>'date',u->'record'->>'id' COLLATE \"C\")
           FROM prepaid_ratings p CROSS JOIN LATERAL jsonb_array_elements(p.new_usage) u
           WHERE p.subscription=r.subscription AND p.month=r.month AND p.revision<=r.revision)),
        'account',d.account,'posted_at',d.posted_at,'receipt',d.receipt,'error',d.error) FROM prepaid_ratings r JOIN prepaid_delivery d ON r.id=d.rating WHERE r.id=$1")
        .bind(id).fetch_optional(&state.pool).await?.ok_or_else(||Problem::not_found("Bewertungsnachweis"))?;
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(row)))
}

pub(crate) async fn metrics(State(state): State<AppState>) -> Result<Json<Value>, Problem> {
    let row = sqlx::query_scalar("SELECT jsonb_build_object('pending', count(*) FILTER(WHERE posted_at IS NULL),
        'failed_attempts_pending', count(*) FILTER(WHERE posted_at IS NULL AND error IS NOT NULL),
        'oldest_pending_seconds', extract(epoch FROM clock_timestamp()-min(received_at) FILTER(WHERE posted_at IS NULL)),
        'posted_updates',count(posted_at) FILTER(WHERE rating IS NOT NULL),
        'posting_p95_seconds',percentile_cont(0.95) WITHIN GROUP (ORDER BY extract(epoch FROM posted_at-received_at)) FILTER(WHERE rating IS NOT NULL),
        'source_lag_max_days',(SELECT max(u.received_on-u.used_on) FROM usage u JOIN prepaid_subscriptions p ON u.subscription_id=p.subscription AND u.used_on>=p.first_month))
        FROM prepaid_delivery")
        .fetch_one(&state.pool).await?;
    Ok(Json(row))
}
