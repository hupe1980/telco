//! Durable protocol invocations, serialized by subscription across replicas.
use crate::{
    App, BASE, Problem, berlin_midnight, invalid, missing,
    rating::{Event, Rating, Tariff},
    unavailable,
    wire::{self, Request},
};
use axum::{
    Json,
    http::{StatusCode, header::LOCATION},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::time::Instant;
use telco_core::Period;
use time::Date;
use uuid::Uuid;

const VALID_SECONDS: i64 = 300;
const GRACE_SECONDS: i64 = 3600;
fn stable(s: &str) -> Uuid {
    let digest = Sha256::digest(s.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}
fn conflict() -> Problem {
    Problem::conflict(
        "charging.sequence",
        "Die Aufruffolge oder der gespeicherte Inhalt weicht ab.",
    )
}
async fn lock(c: &mut PgConnection, sub: Uuid) -> Result<(), Problem> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,15))")
        .bind(sub.to_string())
        .execute(c)
        .await?;
    Ok(())
}
#[derive(sqlx::FromRow)]
struct Session {
    id: Uuid,
    subscription: Uuid,
    account: Uuid,
    pool_id: Uuid,
    kind: String,
    unit: String,
    rating_group: i64,
    day: Date,
    tariff: Value,
    sequence: i64,
    status: String,
    granted_units: i64,
    valid_until: i64,
    grace_until: i64,
}
#[derive(Serialize, Deserialize)]
struct Intent {
    op: String,
    request: Value,
    sequence: i64,
    used: i64,
    authorized: i64,
    grant: i64,
    valid: i64,
    grace: i64,
    now: i64,
    posting: Value,
    holds: Vec<(Uuid, i64)>,
    duration_ms: i64,
}
#[derive(Deserialize)]
struct Budget {
    budget_cents: i64,
    grant_allowed: bool,
}
#[derive(Deserialize)]
struct Receipt {
    funded_cents: i64,
    excess_cents: i64,
    journal: Option<String>,
}
async fn tariff(
    s: &App,
    sub: Uuid,
    account: Uuid,
    day: Date,
    claim: bool,
) -> Result<Tariff, Problem> {
    let t: Tariff = s
        .remote(
            reqwest::Method::POST,
            format!("{}/online-charging/entitlements", s.billd_url),
            Some(
                &json!({"subscription":sub,"account":account,"day":day.to_string(),"claim":claim}),
            ),
        )
        .await?;
    if t.subscription != sub || t.account != account || day < t.from || day > t.through {
        return Err(invalid());
    }
    Ok(t)
}
async fn start(
    s: &App,
    c: &mut PgConnection,
    consumer: &str,
    r: &Request,
    sub: Uuid,
    id: Uuid,
) -> Result<(), Problem> {
    if r.invocation_sequence_number != 0 {
        return Err(conflict());
    }
    let (group, account, kind, unit): (i64, Uuid, String, String) = sqlx::query_as(
        "SELECT rating_group,account,kind,unit
                FROM bindings
                WHERE subscription=$1 AND consumer=$2 AND subscriber=$3 AND rating_group=$4",
    )
    .bind(sub)
    .bind(consumer)
    .bind(&r.subscriber_identifier)
    .bind(i64::from(r.group()?.rating_group))
    .fetch_optional(&mut *c)
    .await?
    .ok_or_else(missing)?;
    r.amounts("create", &unit)?;
    let day = s.today();
    let t = tariff(s, sub, account, day, false).await?;
    Rating::new(s, &t, &unit, &kind, Vec::new(), id, day)?;
    // A correction can change an allowance retrospectively, even inside one book version.
    // Keep settled and outstanding units on their pinned terms until the next clean slice.
    let revised: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM sessions WHERE subscription=$1
         AND day BETWEEN $2 AND $3 AND tariff<>$4 AND (reported_units>0 OR granted_units>0))",
    )
    .bind(sub)
    .bind(t.from)
    .bind(t.through)
    .bind(json!(t))
    .fetch_one(&mut *c)
    .await?;
    if revised {
        return Err(Problem::conflict(
            "charging.tariff",
            "Die Tarifkorrektur betrifft bereits freigegebene oder gemeldete Einheiten.",
        ));
    }
    let pool = stable(&format!(
        "telco:pool:{sub}:{}:{}:{}",
        Period::containing(day),
        t.from,
        t.book_hash
    ));
    let probe = json!({"account":account,"subscription":sub,"session":pool,"month":Period::containing(day).first_day().to_string(),"settle_cents":0});
    let budget: Budget = s
        .remote(
            reqwest::Method::POST,
            format!("{}/prepaid/online-budget", s.accounting_url),
            Some(&probe),
        )
        .await?;
    if !budget.grant_allowed {
        return Err(Problem::conflict(
            "charging.ineligible",
            "Keine Freigabe für dieses Guthabenkonto.",
        ));
    }
    if json!(tariff(s, sub, account, day, true).await?) != json!(t) {
        return Err(Problem::conflict(
            "charging.tariff",
            "Der Tarifstand hat sich geändert.",
        ));
    }
    sqlx::query("INSERT INTO pools(id) VALUES($1) ON CONFLICT DO NOTHING")
        .bind(pool)
        .execute(&mut *c)
        .await?;
    sqlx::query("INSERT INTO sessions(id,consumer,subscriber,charging_id,subscription,account,rating_group,kind,unit,day,pool_id,tariff,valid_until,grace_until)
                VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,0,0)")
        .bind(id)
        .bind(consumer)
        .bind(&r.subscriber_identifier)
        .bind(i64::from(r.charging_id))
        .bind(sub)
        .bind(account)
        .bind(group)
        .bind(kind)
        .bind(unit)
        .bind(day)
        .bind(pool)
        .bind(json!(t))
        .execute(c).await?;
    Ok(())
}
async fn identity(
    s: &App,
    c: &str,
    id: Option<Uuid>,
    r: &Request,
) -> Result<(Uuid, Uuid), Problem> {
    let group = i64::from(r.group()?.rating_group);
    if let Some(id) = id {
        let sub=sqlx::query_scalar("SELECT subscription
                FROM sessions
                WHERE id=$1 AND consumer=$2 AND subscriber=$3 AND charging_id=$4 AND rating_group=$5")
        .bind(id)
        .bind(c)
        .bind(&r.subscriber_identifier)
        .bind(i64::from(r.charging_id))
        .bind(group)
        .fetch_optional(&s.pool).await?.ok_or_else(missing)?;
        Ok((sub, id))
    } else {
        let sub = sqlx::query_scalar(
            "SELECT subscription
                FROM bindings
                WHERE consumer=$1 AND subscriber=$2 AND rating_group=$3",
        )
        .bind(c)
        .bind(&r.subscriber_identifier)
        .bind(group)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(missing)?;
        Ok((
            sub,
            stable(&format!(
                "telco:session:{c}:{}:{}",
                r.subscriber_identifier, r.charging_id
            )),
        ))
    }
}
fn result(id: Uuid, op: &str, body: Value) -> Response {
    if body["multipleUnitInformation"][0]["resultCode"] == "QUOTA_LIMIT_REACHED" {
        let p = Problem::new(
            StatusCode::FORBIDDEN,
            "charging.quota",
            "Das verfügbare Kontingent ist ausgeschöpft.",
        );
        let mut data = json!(p);
        data["cause"] = json!("QUOTA_LIMIT_REACHED");
        return (
            StatusCode::FORBIDDEN,
            [(axum::http::header::CONTENT_TYPE, "application/problem+json")],
            Json(data),
        )
            .into_response();
    }
    match op {
        "create" => (
            StatusCode::CREATED,
            [(LOCATION, format!("{BASE}/{id}"))],
            Json(body),
        )
            .into_response(),
        "release" => StatusCode::NO_CONTENT.into_response(),
        _ => Json(body).into_response(),
    }
}
pub(crate) async fn invoke(
    s: &App,
    consumer: &str,
    requested_id: Option<Uuid>,
    op: &str,
    r: Request,
) -> Result<Response, Problem> {
    let unit = r
        .group()
        .ok()
        .and_then(|g| g.requested_unit.as_ref())
        .map(|u| {
            if u.total_volume.is_some() {
                "data"
            } else {
                "api"
            }
        });
    let channel = match (
        unit,
        r.group().ok().and_then(|g| g.used_unit_container.first()),
    ) {
        (Some(ch), _) => Some(ch),
        (None, Some(u)) => Some(if u.total_volume.is_some() {
            "data"
        } else {
            "api"
        }),
        _ => None,
    };
    let at = Instant::now();
    let answer = process(s, consumer, requested_id, op, r).await;
    if let Some(ch) = channel.filter(|_| op != "release") {
        let refused = answer.as_ref().map_or(true, |r| !r.status().is_success());
        let ms = i64::try_from(at.elapsed().as_millis()).unwrap_or(i64::MAX);
        if let Err(e) = sqlx::query(
            "INSERT INTO decision_counts
                VALUES($1,$2,$3,$4,$5,1)
                ON CONFLICT(day,channel,operation,latency_ms,refused) DO UPDATE
                SET attempts=decision_counts.attempts+1",
        )
        .bind(s.today())
        .bind(ch)
        .bind(op)
        .bind(ms)
        .bind(refused)
        .execute(&s.pool)
        .await
        {
            tracing::error!(error=%e,"decision metric unavailable");
        }
    }
    answer
}
async fn process(
    s: &App,
    consumer: &str,
    requested_id: Option<Uuid>,
    op: &str,
    r: Request,
) -> Result<Response, Problem> {
    let start_time = Instant::now();
    let (sub, id) = identity(s, consumer, requested_id, &r).await?;
    let seq = i64::from(r.invocation_sequence_number);
    let request = json!(r);
    // Finishing a previous intent first makes retries safe even when the remote posting committed.
    while start_time.elapsed() < std::time::Duration::from_secs(10) {
        let mut tx = telco_service::provenance::begin(&s.pool).await?;
        lock(&mut tx, sub).await?;
        if let Some((prior, action, body)) = sqlx::query_as::<_, (Value, String, Value)>(
            "SELECT request,operation,response FROM invocations WHERE session=$1 AND sequence=$2",
        )
        .bind(id)
        .bind(seq)
        .fetch_optional(&mut *tx)
        .await?
        {
            return if prior == request && action == op {
                Ok(result(id, op, body))
            } else {
                Err(conflict())
            };
        }
        if flush(s, &mut tx, sub).await? {
            tx.commit().await?;
            continue;
        }
        let mut entity = sqlx::query_as::<_, Session>("SELECT * FROM sessions WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        if entity.is_none() && op == "create" {
            start(s, &mut tx, consumer, &r, sub, id).await?;
            entity = sqlx::query_as("SELECT * FROM sessions WHERE id=$1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        }
        let row = entity.ok_or_else(missing)?;
        if row.sequence + 1 != seq || row.status == "closed" || (op == "create" && seq != 0) {
            return Err(conflict());
        }
        let (used, want) = r.amounts(op, &row.unit)?;
        let mut intent = prepare(s, &mut tx, &row, op, used, want).await?;
        intent.request = request.clone();
        intent.sequence = seq;
        intent.duration_ms = i64::try_from(start_time.elapsed().as_millis()).unwrap_or(i64::MAX);
        store(&mut tx, &row, &intent).await?;
        tx.commit().await?;
    }
    Err(unavailable())
}
async fn store(c: &mut PgConnection, row: &Session, i: &Intent) -> Result<(), Problem> {
    sqlx::query("INSERT INTO intents(subscription,session,command) VALUES($1,$2,$3)")
        .bind(row.subscription)
        .bind(row.id)
        .bind(json!(i))
        .execute(c)
        .await?;
    Ok(())
}
async fn prepare(
    s: &App,
    c: &mut PgConnection,
    row: &Session,
    op: &str,
    used: i64,
    want: i64,
) -> Result<Intent, Problem> {
    let pinned: Tariff = serde_json::from_value(row.tariff.clone()).map_err(|_| invalid())?;
    let now = s.unix_seconds();
    let fresh =
        op == "create" || (row.status == "open" && now < row.valid_until && row.day == s.today());
    let discrepancy: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM sessions WHERE pool_id=$1 AND reported_units>used_units)",
    )
    .bind(row.pool_id)
    .fetch_one(&mut *c)
    .await?;
    let mut requested = if fresh && !discrepancy && used <= row.granted_units {
        want
    } else {
        0
    };
    if requested > 0 && op != "create" {
        match tariff(s, row.subscription, row.account, s.today(), false).await {
            Ok(t) if json!(t) == row.tariff => {}
            Ok(_) => requested = 0,
            Err(e) if e.status().is_client_error() => requested = 0,
            Err(e) => return Err(e),
        }
    }
    let events = sqlx::query_as::<_, Event>(
        "SELECT id,kind,day,used_units,reported_units,granted_units
                FROM sessions
                WHERE pool_id=$1 AND (id=$2 OR reported_units>0 OR granted_units>0)
                ORDER BY day,id",
    )
    .bind(row.pool_id)
    .bind(row.id)
    .fetch_all(&mut *c)
    .await?;
    let rating = Rating::new(s, &pinned, &row.unit, &row.kind, events, row.id, row.day)?;
    let authorized = if row.status == "expired" || (op != "create" && now >= row.grace_until) {
        0
    } else {
        used.min(row.granted_units)
    };
    // The customer's liability is limited by granted consumption. Gross delivered
    // value includes every prior report, so a late chunk cannot reuse a free tier.
    let settle = rating.delivered(used)?;
    let funded_limit = rating.settlement(authorized)?;
    let excess = settle.saturating_sub(funded_limit).max(0);
    let base = rating.total(authorized, true, 0)?;
    let month = Period::containing(row.day).first_day();
    let mut posting = json!({"account":row.account,"subscription":row.subscription,"session":row.pool_id,"month":month.to_string(),"settle_cents":settle,"covered_cents":excess});
    let budget: Budget = s
        .remote(
            reqwest::Method::POST,
            format!("{}/prepaid/online-budget", s.accounting_url),
            Some(&posting),
        )
        .await?;
    let other = base
        .checked_sub(rating.total(authorized, false, 0)?)
        .filter(|x| *x >= 0)
        .ok_or_else(invalid)?;
    let (grant, reserve) = if budget.grant_allowed && requested > 0 {
        rating.affordable(
            authorized,
            requested,
            budget.budget_cents.saturating_sub(other),
        )?
    } else {
        (0, 0)
    };
    let hold = other.checked_add(reserve).ok_or_else(invalid)?;
    let wseq: i64 = sqlx::query_scalar("SELECT sequence+1 FROM pools WHERE id=$1")
        .bind(row.pool_id)
        .fetch_one(&mut *c)
        .await?;
    posting["sequence"] = json!(wseq);
    posting["reserve_cents"] = json!(hold);
    posting["grant"] = json!(grant > 0);
    let valid = (now + VALID_SECONDS).min(berlin_midnight(row.day.next_day().ok_or_else(invalid)?));
    let (valid, grace) = if fresh {
        (valid, valid + GRACE_SECONDS)
    } else {
        (row.valid_until, row.grace_until)
    };
    Ok(Intent {
        op: op.into(),
        request: Value::Null,
        sequence: 0,
        used,
        authorized,
        grant,
        valid,
        grace,
        now,
        posting,
        holds: rating.entitlement_holds(authorized, grant)?,
        duration_ms: 0,
    })
}
async fn flush(s: &App, c: &mut PgConnection, sub: Uuid) -> Result<bool, Problem> {
    let pending: Option<(Uuid, Value)> =
        sqlx::query_as("SELECT session,command FROM intents WHERE subscription=$1 FOR UPDATE")
            .bind(sub)
            .fetch_optional(&mut *c)
            .await?;
    let Some((id, command)) = pending else {
        return Ok(false);
    };
    let i: Intent = serde_json::from_value(command).map_err(|_| invalid())?;
    let row: Session = sqlx::query_as("SELECT * FROM sessions WHERE id=$1")
        .bind(id)
        .fetch_one(&mut *c)
        .await?;
    let at = Instant::now();
    let receipt: Receipt = match s
        .remote(
            reqwest::Method::POST,
            format!("{}/prepaid/online-postings", s.accounting_url),
            Some(&i.posting),
        )
        .await
    {
        Ok(receipt) => receipt,
        Err(e) if e.code() == "charging.budget" => {
            sqlx::query("DELETE FROM intents WHERE subscription=$1")
                .bind(sub)
                .execute(c)
                .await?;
            return Ok(true);
        }
        Err(e) => return Err(e),
    };
    for (target, hold) in &i.holds {
        sqlx::query("UPDATE sessions SET held_cents=$2 WHERE id=$1 AND held_cents<>$2")
            .bind(target)
            .bind(hold)
            .execute(&mut *c)
            .await?;
    }
    let serial = i.posting["sequence"].as_i64().ok_or_else(invalid)?;
    sqlx::query("UPDATE pools SET sequence=$2 WHERE id=$1")
        .bind(row.pool_id)
        .bind(serial)
        .execute(&mut *c)
        .await?;
    let status = if i.op == "create" && i.grant == 0 {
        "closed"
    } else if i.op == "expiry" {
        "expired"
    } else if i.op == "release" {
        "closed"
    } else if row.status == "expired" {
        "expired"
    } else {
        "open"
    };
    let seq = if i.op == "expiry" {
        row.sequence
    } else {
        i.sequence
    };
    sqlx::query("UPDATE sessions
                SET status=$2,sequence=$3,used_units=used_units+$4,granted_units=$5,valid_until=$6,grace_until=$7,reported_units=reported_units+$8
                WHERE id=$1")
        .bind(id)
        .bind(status)
        .bind(seq)
        .bind(i.authorized)
        .bind(i.grant)
        .bind(i.valid)
        .bind(i.grace)
        .bind(i.used)
        .execute(&mut *c).await?;
    if i.op != "expiry" {
        record(c, row, i, receipt, at).await?;
    }
    sqlx::query("DELETE FROM intents WHERE subscription=$1")
        .bind(sub)
        .execute(c)
        .await?;
    Ok(true)
}
async fn deliver_reports(s: &App) -> Result<(), Problem> {
    let rows:Vec<(Uuid,Value)>=sqlx::query_as("SELECT id,jsonb_build_object('day',day,'subscription',subscription,'kind',kind,'quantity',quantity)
                FROM reports
                WHERE NOT delivered AND retry_at<=$1
                ORDER BY retry_at,day,id
                LIMIT 32")
        .bind(s.unix_seconds())
        .fetch_all(&s.pool).await?;
    for (id, body) in rows {
        let sent = s
            .client
            .put(format!("{}/online-charging/reports/{id}", s.billd_url))
            .bearer_auth(&s.token)
            .json(&body)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success());
        sqlx::query("UPDATE reports SET delivered=$2,retry_at=$3 WHERE id=$1 AND NOT delivered")
            .bind(id)
            .bind(sent)
            .bind(s.unix_seconds() + 10)
            .execute(&s.pool)
            .await?;
    }
    Ok(())
}
async fn maintain(s: &App, sub: Uuid) -> Result<(), Problem> {
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let acquired: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,15))")
            .bind(sub.to_string())
            .fetch_one(&mut *tx)
            .await?;
    if !acquired {
        return Ok(());
    }
    if !flush(s, &mut tx, sub).await? {
        let row: Option<Session> = sqlx::query_as(
            "SELECT *
                FROM sessions
                WHERE subscription=$1 AND status='open' AND grace_until<=$2
                ORDER BY grace_until
                LIMIT 1",
        )
        .bind(sub)
        .bind(s.unix_seconds())
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = row {
            let i = prepare(s, &mut tx, &row, "expiry", 0, 0).await?;
            store(&mut tx, &row, &i).await?;
            tx.commit().await?;
            let mut delivery = telco_service::provenance::begin(&s.pool).await?;
            lock(&mut delivery, sub).await?;
            flush(s, &mut delivery, sub).await?;
            delivery.commit().await?;
            return Ok(());
        }
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn sweep(s: &App) -> Result<(), Problem> {
    let subs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT subscription FROM intents UNION
         SELECT subscription FROM sessions WHERE status='open' AND grace_until<=$1",
    )
    .bind(s.unix_seconds())
    .fetch_all(&s.pool)
    .await?;
    let mut failure = None;
    for sub in subs {
        if let Err(err) = maintain(s, sub).await {
            failure = Some(err);
        }
    }
    deliver_reports(s).await?;
    failure.map_or(Ok(()), Err)
}
async fn record(
    c: &mut PgConnection,
    row: Session,
    i: Intent,
    receipt: Receipt,
    at: Instant,
) -> Result<(), Problem> {
    let id = row.id;
    let seq = i.sequence;
    let sub = row.subscription;
    let request: Request = serde_json::from_value(i.request.clone()).map_err(|_| invalid())?;
    let (_, want) = request.amounts(&i.op, &row.unit)?;
    let body = wire::response(
        i.now,
        seq,
        row.rating_group,
        &row.unit,
        want,
        i.grant,
        (i.valid - i.now).max(0),
    )?;
    let hold = i
        .holds
        .iter()
        .find(|(key, _)| *key == id)
        .ok_or_else(invalid)?
        .1;
    let report = (i.used > 0).then(|| stable(&format!("telco:online:{id}:{seq}")));
    let latency = i
        .duration_ms
        .saturating_add(i64::try_from(at.elapsed().as_millis()).unwrap_or(i64::MAX));
    sqlx::query("INSERT INTO invocations(session,sequence,operation,request,response,used_units,granted_units,settled_cents,held_cents,funded_cents,excess_cents,journal,report_id,duration_ms)
                VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)")
        .bind(id)
        .bind(seq)
        .bind(i.op)
        .bind(i.request)
        .bind(body)
        .bind(i.used)
        .bind(i.grant)
        .bind(i.posting["settle_cents"].as_i64().ok_or_else(invalid)?)
        .bind(hold)
        .bind(receipt.funded_cents)
        .bind(receipt.excess_cents)
        .bind(receipt.journal)
        .bind(report)
        .bind(latency)
        .execute(&mut *c).await?;
    if let Some(report) = report {
        sqlx::query(
            "INSERT INTO reports(id,subscription,day,kind,quantity) VALUES($1,$2,$3,$4,$5)",
        )
        .bind(report)
        .bind(sub)
        .bind(row.day)
        .bind(row.kind)
        .bind(i.used)
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}
