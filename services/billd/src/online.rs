//! Online usage has one rating owner per subscription and service month.
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{StatusCode, header::CACHE_CONTROL},
    response::IntoResponse,
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use telco_core::{Period, period::date_str, units::Measure};
use telco_service::auth::{Caller, Role};
use time::Date;
use uuid::Uuid;

use crate::{
    AppState,
    api::{Body, Id, Params},
    billing::{UsageIn, lock_usage_accounts},
    books::Registry,
    problem::Problem,
};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/online-charging/entitlements", post(entitlement))
        .route("/online-charging/reports/{id}", put(report))
        .route("/online-charging/reconciliation", get(reconciliation))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entitlement {
    #[serde(default = "claim_by_default")]
    claim: bool,
    account: Uuid,
    subscription: Uuid,
    #[serde(with = "date_str")]
    day: Date,
}

const fn claim_by_default() -> bool {
    true
}

fn unavailable() -> Problem {
    Problem::conflict(
        "online.entitlement",
        "Für diesen Anschluss und Leistungstag ist keine Online-Bewertung möglich.",
    )
}

async fn entitlement(
    State(s): State<AppState>,
    Body(b): Body<Entitlement>,
) -> Result<Json<Value>, Problem> {
    if b.day != s.today() {
        return Err(unavailable());
    }
    let month = Period::containing(b.day);
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    lock_usage_accounts(&mut tx, std::iter::once(b.subscription)).await?;
    let window: crate::projection::OnlineWindow = sqlx::query_as(
        "SELECT p.book_version AS book,p.plan,s.active_from AS start,GREATEST(s.active_from,lower(p.valid),$4) AS from_on,
         LEAST(s.ends_on,upper(p.valid)-1,c.termination_effective_on-1,$5) AS through
         FROM prepaid_subscriptions e JOIN subscriptions s ON s.id=e.subscription
         JOIN contracts c ON c.id=s.contract_id JOIN plan_slices p ON p.subscription_id=s.id
         WHERE e.subscription=$1 AND e.account=$2 AND c.billing_account_id=$2 AND e.first_month<=$4
           AND s.state='active' AND c.state='effective' AND p.valid @> $3::date
           AND s.active_from<=$3 AND (s.ends_on IS NULL OR s.ends_on >= $3)
           AND (c.termination_effective_on IS NULL OR c.termination_effective_on>$3)",
    )
    .bind(b.subscription)
    .bind(b.account)
    .bind(b.day)
    .bind(month.first_day())
    .bind(month.last_day())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(unavailable)?;
    let authoritative =
        crate::projection::current_online_window(&s.source, b.account, b.subscription, b.day)
            .await
            .map_err(|_| {
                Problem::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "online.source-unavailable",
                    "Der aktuelle Vertragsstand ist vorübergehend nicht erreichbar.",
                )
            })?;
    if authoritative.as_ref() != Some(&window) {
        return Err(unavailable());
    }
    let crate::projection::OnlineWindow {
        book,
        plan,
        start,
        from_on: from,
        through,
    } = window;
    let tariff = s
        .books
        .get(&book)
        .filter(|pricebook| pricebook.plan(&plan).is_some())
        .ok_or_else(unavailable)?;
    if !owned(&mut tx, b.subscription, month).await? {
        let dirty:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM usage WHERE subscription_id=$1 AND used_on BETWEEN $2 AND $3)
           OR EXISTS(SELECT FROM mobile_usage WHERE subscription_id=$1 AND used_on BETWEEN $2 AND $3 AND status='held')
           OR EXISTS(SELECT FROM bills WHERE billing_account_id=$4 AND (kind='final' OR (kind='invoice' AND period>$2)))")
           .bind(b.subscription).bind(month.first_day()).bind(month.last_day()).bind(b.account).fetch_one(&mut *tx).await?;
        if dirty {
            return Err(unavailable());
        }
        if b.claim {
            sqlx::query("INSERT INTO online_months VALUES($1,$2)")
                .bind(b.subscription)
                .bind(month.first_day())
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(Json(
        json!({"account":b.account,"subscription":b.subscription,"book":book,"book_hash":tariff.hash(),"plan":plan,
        "start":start.to_string(),"from":from.to_string(),"through":through.to_string()}),
    ))
}

pub(crate) async fn owned(
    conn: &mut PgConnection,
    sub: Uuid,
    month: Period,
) -> Result<bool, Problem> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM online_months WHERE subscription=$1 AND month=$2)",
    )
    .bind(sub)
    .bind(month.first_day())
    .fetch_one(conn)
    .await?)
}

async fn channel(
    conn: &mut PgConnection,
    books: &Registry,
    record: &UsageIn,
) -> Result<&'static str, Problem> {
    let book: Option<String> = sqlx::query_scalar(
        "SELECT book_version FROM plan_slices WHERE subscription_id=$1 AND valid @> $2::date",
    )
    .bind(record.subscription)
    .bind(record.date)
    .fetch_optional(conn)
    .await?;
    let measure = book
        .and_then(|b| books.get(&b))
        .and_then(|b| b.kind(&record.kind))
        .map(|k| k.measure);
    Ok(match measure {
        Some(Measure::Bytes) => "data",
        Some(Measure::Count) => "api",
        _ => "other",
    })
}

/// Some(true) records a new secondary observation; Some(false) replays one.
pub(crate) async fn copy(
    conn: &mut PgConnection,
    books: &Registry,
    source: &str,
    today: Date,
    r: &UsageIn,
) -> Result<Option<bool>, Problem> {
    let month = Period::containing(r.date);
    if !owned(conn, r.subscription, month).await? {
        return if r.online_report.is_some() {
            Err(unavailable())
        } else {
            Ok(None)
        };
    }
    if r.date > today
        || r.online_report.is_some_and(|id| id.is_nil())
        || r.id.is_empty()
        || r.id.len() > 128
        || r.kind.is_empty()
        || r.kind.len() > 64
    {
        return Err(invalid());
    }
    let qty = i64::try_from(r.quantity).map_err(|_| invalid())?;
    let channel = channel(conn, books, r).await?;
    let inserted=sqlx::query("INSERT INTO online_copies(subscription,month,used_on,source,record_key,report,kind,quantity,channel)
       VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
       .bind(r.subscription).bind(month.first_day()).bind(r.date).bind(source).bind(&r.id).bind(r.online_report)
       .bind(&r.kind).bind(qty).bind(channel).execute(&mut *conn).await?.rows_affected()==1;
    if !inserted {
        let same:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM online_copies WHERE subscription=$1 AND source=$2 AND record_key=$3
          AND report IS NOT DISTINCT FROM $4 AND kind=$5 AND used_on=$6 AND quantity=$7)").bind(r.subscription).bind(source)
          .bind(&r.id).bind(r.online_report).bind(&r.kind).bind(r.date).bind(qty).fetch_one(conn).await?;
        if !same {
            return Err(conflict());
        }
    }
    Ok(Some(inserted))
}

fn invalid() -> Problem {
    Problem::invalid("request.invalid", "Ungültiger Online-Nutzungsnachweis.")
}
fn conflict() -> Problem {
    Problem::conflict(
        "online.conflict",
        "Für diese Kennung besteht bereits ein abweichender Nutzungsnachweis.",
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    subscription: Uuid,
    #[serde(with = "date_str")]
    day: Date,
    kind: String,
    quantity: i64,
}

async fn report(
    State(s): State<AppState>,
    Id(id): Id,
    Body(b): Body<Report>,
) -> Result<StatusCode, Problem> {
    if id.is_nil() || b.quantity <= 0 || b.day > s.today() || b.kind.is_empty() || b.kind.len() > 64
    {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    lock_usage_accounts(&mut tx, std::iter::once(b.subscription)).await?;
    let month = Period::containing(b.day);
    if !owned(&mut tx, b.subscription, month).await? {
        return Err(unavailable());
    }
    let usage = UsageIn {
        subscription: b.subscription,
        id: format!("online:{id}"),
        kind: b.kind.clone(),
        quantity: u64::try_from(b.quantity).map_err(|_| invalid())?,
        date: b.day,
        online_report: None,
    };
    let channel = channel(&mut tx, &s.books, &usage).await?;
    let inserted = sqlx::query(
        "INSERT INTO online_reports(id,subscription,month,used_on,kind,quantity,channel)
        VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(b.subscription)
    .bind(month.first_day())
    .bind(b.day)
    .bind(&b.kind)
    .bind(b.quantity)
    .bind(channel)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if inserted {
        crate::billing::store_call(&mut tx, s.today(), &usage).await?;
        sqlx::query("UPDATE usage SET online_report=$3 WHERE subscription_id=$1 AND usage_id=$2")
            .bind(usage.subscription)
            .bind(&usage.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        crate::api::meter::observe(&mut tx, &s.books, b.subscription, b.day, s.today()).await?;
    } else {
        let same:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM online_reports WHERE id=$1 AND subscription=$2 AND used_on=$3 AND kind=$4 AND quantity=$5)")
            .bind(id).bind(b.subscription).bind(b.day).bind(b.kind).bind(b.quantity).fetch_one(&mut *tx).await?;
        if !same {
            return Err(conflict());
        }
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    month: Option<Period>,
    after: Option<i64>,
}
async fn reconciliation(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Params(q): Params<Query>,
) -> Result<impl IntoResponse, Problem> {
    let month = q.month.unwrap_or_else(|| Period::containing(s.today()));
    let after = q.after.unwrap_or(0);
    if after < 0 {
        return Err(invalid());
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let counts:Vec<(String,String,i64)>=sqlx::query_as("SELECT channel,status,count(*) FROM online_reconciliation WHERE month=$1 GROUP BY channel,status
        UNION ALL SELECT 'other','unmatched',total FROM voice_online_unmatched WHERE month=$1
        UNION ALL SELECT r.channel,'missing_copies',count(*) FROM online_reports r WHERE r.month=$1 AND NOT EXISTS(
           SELECT FROM online_copies c WHERE c.subscription=r.subscription AND c.report=r.id) GROUP BY r.channel")
        .bind(month.first_day()).fetch_all(&mut *tx).await?;
    let empty =
        json!({"matched":0,"unmatched":0,"pending_reports":0,"conflicting":0,"missing_copies":0});
    let mut metrics = empty.clone();
    metrics["channels"] = json!({"data":empty,"api":empty,"other":empty});
    for (channel, status, n) in counts {
        metrics[&status] = json!(metrics[&status].as_i64().unwrap_or_default() + n);
        let subtotal = metrics["channels"][&channel][&status]
            .as_i64()
            .unwrap_or_default();
        metrics["channels"][channel][status] = json!(subtotal + n);
    }
    let mut entries: Vec<Value> = if caller.role == Role::Operator {
        sqlx::query_scalar(
            "SELECT to_jsonb(c)-'month' || jsonb_build_object('quantity',quantity::text)
        FROM online_reconciliation c WHERE month=$1 AND id>$2 ORDER BY id LIMIT 51",
        )
        .bind(month.first_day())
        .bind(after)
        .fetch_all(&mut *tx)
        .await?
    } else {
        Vec::new()
    };
    let next = if entries.len() > 50 {
        entries.pop();
        entries.last().and_then(|r| r["id"].as_i64())
    } else {
        None
    };
    tx.commit().await?;
    metrics["month"] = json!(month);
    metrics["entries"] = json!(entries);
    metrics["next"] = json!(next);
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(metrics)))
}
