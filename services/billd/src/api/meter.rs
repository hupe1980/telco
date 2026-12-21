//! The consumer's measured volume, closing evidence and free warning deliveries.
mod page;

use std::collections::BTreeMap;

use axum::extract::State;
use axum::http::{StatusCode, header::CACHE_CONTROL};
use axum::response::{Html, IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use telco_core::Period;
use telco_core::document::VolumeStatement;
use telco_core::units::Measure;
use telco_render::view::data_volume;
use telco_service::auth::{Caller, Role};
use time::Date;
use uuid::Uuid;

use super::{AppState, Body, Id, Params, Problem};
use crate::books::Registry;

#[derive(Default)]
struct Readings {
    volumes: Vec<VolumeStatement>,
    totals: BTreeMap<&'static str, u128>,
    received: Option<Date>,
    used: Option<Date>,
}

fn missing() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "not-found",
        "Anschluss nicht gefunden.",
    )
}

// The rating engine starts a distinct allowance at each plan slice. Include unused
// allowances so a quiet subscriber still receives their closing figures.
async fn readings(
    conn: &mut PgConnection,
    books: &Registry,
    id: Uuid,
    period: Period,
    through: Date,
) -> Result<Readings, Problem> {
    let mut out = Readings::default();
    let slices: Vec<(String, String, Date, Date)> = sqlx::query_as(
        "SELECT p.plan,p.book_version,GREATEST(lower(p.valid),s.active_from,$2),
                LEAST(upper(p.valid)-1,s.ends_on,$3)
         FROM plan_slices p JOIN subscriptions s ON s.id=p.subscription_id
         JOIN contracts c ON c.id=s.contract_id
         WHERE s.id=$1 AND c.consumer AND s.active_from IS NOT NULL AND
               p.valid && daterange($2,$3,'[]') AND s.active_from <= $3 AND
               (s.ends_on IS NULL OR s.ends_on >= $2)
         ORDER BY lower(p.valid)",
    )
    .bind(id)
    .bind(period.first_day())
    .bind(period.last_day())
    .fetch_all(&mut *conn)
    .await?;
    for (plan, reference, from, to) in slices {
        if from > to || from > through {
            continue;
        }
        let Some(book) = books.get(&reference) else {
            continue;
        };
        let Some(plan) = book.plan(&plan) else {
            continue;
        };
        let rows: Vec<(String, String, Date, Date)> = sqlx::query_as(
            "SELECT kind,SUM(quantity)::text,MAX(used_on),MAX(received_on)
             FROM usage WHERE subscription_id=$1 AND used_on BETWEEN $2 AND $3 GROUP BY kind",
        )
        .bind(id)
        .bind(from)
        .bind(through.min(to))
        .fetch_all(&mut *conn)
        .await?;
        let mut used = BTreeMap::new();
        for (kind, count, used_on, received_on) in rows {
            let count: u128 = count.parse().map_err(|_| {
                Problem::invalid("request.invalid", "Verbrauch außerhalb des Wertebereichs.")
            })?;
            if let Some(kind) = book.kind(&kind) {
                let unit = match kind.measure {
                    Measure::Bytes => "bytes",
                    Measure::Seconds => "seconds",
                    Measure::Count => "messages",
                };
                *out.totals.entry(unit).or_default() += count;
            }
            out.received = out.received.max(Some(received_on));
            out.used = out.used.max(Some(used_on));
            used.insert(kind, count);
        }
        for (key, allowance) in &plan.allowances {
            if !allowance
                .kinds
                .iter()
                .any(|k| book.kind(k).is_some_and(|k| k.measure == Measure::Bytes))
            {
                continue;
            }
            let bytes: u128 = allowance.kinds.iter().filter_map(|k| used.get(k)).sum();
            out.volumes.push(VolumeStatement {
                subscription: id.to_string(),
                allowance: key.clone(),
                label: allowance.label.clone(),
                from,
                to,
                // Keep the displayed share below 80% until the actual threshold is reached.
                percent: {
                    let tenths = (bytes * 1_000)
                        .checked_div(u128::from(allowance.units))
                        .unwrap_or(0);
                    format!("{}.{:01}", tenths / 10, tenths % 10)
                },
                coverage_through: None,
                used_bytes: bytes.to_string(),
                agreed_bytes: allowance.units.to_string(),
            });
        }
    }
    Ok(out)
}

pub(crate) async fn closing(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    period: Period,
) -> Result<Vec<VolumeStatement>, Problem> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT s.id FROM subscriptions s JOIN contracts c ON c.id=s.contract_id
         WHERE c.billing_account_id=$1 AND c.consumer AND s.active_from <= $2
           AND (s.ends_on IS NULL OR s.ends_on >= $3) ORDER BY s.id",
    )
    .bind(account)
    .bind(period.last_day())
    .bind(period.first_day())
    .fetch_all(&mut *conn)
    .await?;
    let mut result = Vec::new();
    for id in ids {
        let mut volumes = readings(conn, books, id, period, period.last_day())
            .await?
            .volumes;
        if !volumes.is_empty() {
            let (covered, _) = contiguous(conn, id, period, period.last_day()).await?;
            for v in &mut volumes {
                v.coverage_through = covered.filter(|d| *d >= v.from).map(|d| d.min(v.to));
            }
            result.extend(volumes);
        }
    }
    Ok(result)
}

struct Decision {
    key: String,
    kind: &'static str,
    rule: &'static str,
    message: String,
    enabled: bool,
}

pub(crate) async fn observe(
    conn: &mut PgConnection,
    books: &Registry,
    id: Uuid,
    used_on: Date,
    today: Date,
) -> Result<(), Problem> {
    let period = Period::containing(used_on);
    crate::prepaid::observe(conn, books, id, period, today).await?;
    let data = readings(conn, books, id, period, today).await?;
    let enabled = preference_of(conn, id).await?;
    let mut decisions = Vec::new();
    for v in data.volumes {
        let used: u128 = v.used_bytes.parse().expect("decimal count");
        let agreed: u64 = v.agreed_bytes.parse().expect("tariff count");
        if agreed > 0 && used >= (u128::from(agreed) * 4).div_ceil(5) {
            decisions.push(Decision {
                key: format!("allowance/{}/{}", v.from, v.allowance),
                kind: "allowance",
                rule: telco_core::rules::TKTV_9_VOLUME.id,
                message: format!(
                    "Mindestens 80 % des vereinbarten Datenvolumens sind verbraucht: {} von {} ({}).",
                    data_volume(&v.used_bytes),
                    data_volume(&v.agreed_bytes),
                    v.label
                ),
                enabled,
            });
        }
    }
    let rules: Vec<(String, i64, Date)> = sqlx::query_as(
        "SELECT DISTINCT ON (unit) unit,threshold,effective_on FROM mobile_warning_policy
         WHERE effective_on <= $1 ORDER BY unit,effective_on DESC",
    )
    .bind(period.first_day())
    .fetch_all(&mut *conn)
    .await?;
    for (unit, threshold, revision) in rules {
        let count = data.totals.get(unit.as_str()).copied().unwrap_or_default();
        if count >= u128::try_from(threshold).expect("positive policy threshold") {
            let label = match unit.as_str() {
                "bytes" => "Byte",
                "seconds" => "Gesprächssekunden",
                _ => "Nachrichten",
            };
            decisions.push(Decision {
                key: format!("excessive/{unit}"),
                kind: "excessive",
                rule: telco_core::rules::TKTV_10_WARNING.id,
                message: format!(
                    "Ungewöhnlich hoher Verbrauch im Abrechnungsmonat {period}: {count} {label}. \
                     Warnschwelle: {threshold} {label} (Regel vom {revision}). Prüfen Sie Ihren \
                     Verbrauch im Kundencenter oder wenden Sie sich an den Kundenservice."
                ),
                enabled: true,
            });
        }
    }
    for decision in decisions {
        let state = if decision.enabled {
            "pending"
        } else {
            "suppressed"
        };
        sqlx::query(
            "INSERT INTO mobile_warnings(id,subscription_id,period,decision_key,kind,message,decided_on,state,rule)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(subscription_id,period,decision_key) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(period.first_day())
        .bind(decision.key)
        .bind(decision.kind)
        .bind(decision.message)
        .bind(today)
        .bind(state)
        .bind(decision.rule)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn preference_of(conn: &mut PgConnection, id: Uuid) -> Result<bool, Problem> {
    Ok(
        sqlx::query_scalar("SELECT enabled FROM mobile_meter_preferences WHERE subscription_id=$1")
            .bind(id)
            .fetch_optional(conn)
            .await?
            .unwrap_or(true),
    )
}

async fn account(conn: &mut PgConnection, id: Uuid, role: Role) -> Result<Uuid, Problem> {
    let scoped = match role {
        Role::Customer(owner) => Some(owner),
        Role::Operator | Role::Read => None,
        _ => return Err(missing()),
    };
    sqlx::query_scalar("SELECT c.billing_account_id FROM subscriptions s JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 AND c.consumer AND ($2::uuid IS NULL OR c.billing_account_id=$2)")
        .bind(id).bind(scoped).fetch_optional(conn).await?.ok_or_else(missing)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    period: Option<Period>,
}

#[derive(Serialize, sqlx::FromRow)]
struct CustomerNotice {
    kind: String,
    decided_on: String,
    message: String,
}

#[derive(Serialize)]
struct Meter {
    subscription: Uuid,
    period: Period,
    closed: bool,
    volumes: Vec<VolumeStatement>,
    notices: Vec<CustomerNotice>,
    notice_enabled: bool,
    last_usage_on: Option<String>,
    last_received_on: Option<String>,
    coverage_through: Option<String>,
    feed_state: &'static str,
}

async fn snapshot(s: &AppState, id: Uuid, caller: &Caller, q: Query) -> Result<Meter, Problem> {
    let today = s.today();
    let period = q.period.unwrap_or_else(|| Period::containing(today));
    if period.first_day() > today {
        return Err(Problem::invalid(
            "request.invalid",
            "Der Abrechnungsmonat liegt in der Zukunft.",
        ));
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let owner = account(&mut tx, id, caller.role).await?;
    let current = readings(&mut tx, &s.books, id, period, today).await?;
    let sealed: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT content->'data_volumes' FROM bills
         WHERE billing_account_id=$1 AND period=$2",
    )
    .bind(owner)
    .bind(period.next().first_day())
    .fetch_optional(&mut *tx)
    .await?;
    let closed = sealed.is_some();
    let mut volumes: Vec<VolumeStatement> = if let Some(value) = sealed {
        let all: Vec<VolumeStatement> = serde_json::from_value(value).map_err(|_| {
            Problem::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Gespeicherte Volumenangaben sind ungültig.",
            )
        })?;
        all.into_iter()
            .filter(|v| v.subscription == id.to_string())
            .collect()
    } else {
        current.volumes
    };
    let (covered, due) = contiguous(&mut tx, id, period, today).await?;
    let covered = if closed && !volumes.is_empty() {
        volumes.iter().filter_map(|v| v.coverage_through).max()
    } else {
        for v in &mut volumes {
            v.coverage_through = covered.filter(|d| *d >= v.from).map(|d| d.min(v.to));
        }
        covered
    };
    let feed_state = match (covered, due) {
        (Some(day), Some(last)) if day == last => "complete",
        (Some(_), _) => "partial",
        _ => "unconfirmed",
    };
    let notices: Vec<CustomerNotice> = sqlx::query_as(
        "SELECT kind,decided_on::text,message FROM mobile_warnings
         WHERE subscription_id=$1 AND period=$2 AND state <> 'suppressed' ORDER BY id",
    )
    .bind(id)
    .bind(period.first_day())
    .fetch_all(&mut *tx)
    .await?;
    let notice_enabled = preference_of(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Meter {
        subscription: id,
        period,
        closed,
        volumes,
        notices,
        notice_enabled,
        last_usage_on: current.used.map(|d| d.to_string()),
        last_received_on: current.received.map(|d| d.to_string()),
        coverage_through: covered.map(|d| d.to_string()),
        feed_state,
    })
}

pub(super) async fn view(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Params(q): Params<Query>,
) -> Result<Response, Problem> {
    Ok((
        [(CACHE_CONTROL, "private, no-store")],
        Json(snapshot(&s, id, &c, q).await?),
    )
        .into_response())
}

pub(super) async fn html(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Params(q): Params<Query>,
) -> Result<Response, Problem> {
    let m = snapshot(&s, id, &c, q).await?;
    let document = page::render(&m, matches!(c.role, Role::Customer(_) | Role::Operator));
    Ok((
        [(CACHE_CONTROL, "private, no-store")],
        Html(document.into_string()),
    )
        .into_response())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preference {
    enabled: bool,
}

pub(super) async fn preference(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(pref): Body<Preference>,
) -> Result<Json<Preference>, Problem> {
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let owner = account(&mut tx, id, c.role).await?;
    // Use the same account lock as usage admission and sealing.
    sqlx::query("SELECT id FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO mobile_meter_preferences(subscription_id,enabled) VALUES($1,$2) ON CONFLICT(subscription_id) DO UPDATE SET enabled=excluded.enabled")
        .bind(id).bind(pref.enabled).execute(&mut *tx).await?;
    if !pref.enabled {
        sqlx::query("UPDATE mobile_warnings SET state='suppressed' WHERE subscription_id=$1 AND kind='allowance' AND state IN ('pending','failed')")
            .bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(Json(pref))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Queue {
    after: Option<Uuid>,
    limit: Option<u16>,
    state: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
pub(super) struct Warning {
    id: Uuid,
    subscription_id: Uuid,
    period: String,
    kind: String,
    rule: String,
    message: String,
    decided_on: String,
    state: String,
    deliveries: serde_json::Value,
}

pub(super) async fn warnings(
    State(s): State<AppState>,
    Params(q): Params<Queue>,
) -> Result<Response, Problem> {
    let limit = q.limit.unwrap_or(50);
    let state = q.state.as_deref().unwrap_or("outstanding");
    if !(1..=100).contains(&limit)
        || !matches!(
            state,
            "outstanding" | "pending" | "delivered" | "failed" | "suppressed"
        )
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Status oder Seitengröße ungültig.",
        ));
    }
    let rows:Vec<Warning>=sqlx::query_as("SELECT id,subscription_id,to_char(period,'YYYY-MM') AS period,kind,rule,message,decided_on::text,state,
        COALESCE((SELECT jsonb_agg(jsonb_build_object('outcome',outcome,'reference',reference,'actor',actor,'recorded_on',recorded_on)
        ORDER BY recorded_on,reference) FROM mobile_warning_deliveries WHERE warning_id=w.id),'[]'::jsonb) AS deliveries
        FROM mobile_warnings w WHERE id>$1 AND (state=$2 OR ($2='outstanding' AND state IN ('pending','failed'))) ORDER BY id LIMIT $3")
        .bind(q.after.unwrap_or_default()).bind(state).bind(i64::from(limit)).fetch_all(&s.pool).await?;
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(rows)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    outcome: String,
    reference: String,
}

pub(super) async fn delivery(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Id(id): Id,
    Body(d): Body<Delivery>,
) -> Result<StatusCode, Problem> {
    if !matches!(d.outcome.as_str(), "delivered" | "failed") || !valid_reference(&d.reference) {
        return Err(Problem::invalid(
            "request.invalid",
            "Zustellergebnis oder Belegkennung ungültig.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let current: String =
        sqlx::query_scalar("SELECT state FROM mobile_warnings WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                Problem::new(
                    StatusCode::NOT_FOUND,
                    "not-found",
                    "Hinweis nicht gefunden.",
                )
            })?;
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT outcome FROM mobile_warning_deliveries WHERE warning_id=$1 AND reference=$2",
    )
    .bind(id)
    .bind(&d.reference)
    .fetch_optional(&mut *tx)
    .await?;
    match existing {
        Some(outcome) if outcome == d.outcome => return Ok(StatusCode::NO_CONTENT),
        Some(_) => {
            return Err(Problem::conflict(
                "mobile.warning-conflict",
                "Belegkennung bereits mit anderem Ergebnis gespeichert.",
            ));
        }
        None if matches!(current.as_str(), "delivered" | "suppressed") => {
            return Err(Problem::conflict(
                "mobile.warning-conflict",
                "Der Hinweis ist bereits abgeschlossen.",
            ));
        }
        None => {}
    }
    sqlx::query("INSERT INTO mobile_warning_deliveries(warning_id,reference,outcome,actor,recorded_on) VALUES($1,$2,$3,$4,$5)")
        .bind(id).bind(&d.reference).bind(&d.outcome).bind(caller.name).bind(s.today()).execute(&mut *tx).await?;
    sqlx::query("UPDATE mobile_warnings SET state=$2 WHERE id=$1")
        .bind(id)
        .bind(&d.outcome)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirmation {
    #[serde(with = "telco_core::period::date_str")]
    day: Date,
    reference: String,
}

pub(super) async fn coverage(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(body): Body<Confirmation>,
) -> Result<StatusCode, Problem> {
    if body.day > s.today() || !valid_reference(&body.reference) {
        return Err(Problem::invalid(
            "request.invalid",
            "Stichtag oder Belegkennung ungültig.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let owner = account(&mut tx, id, c.role).await?;
    sqlx::query("SELECT id FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM subscriptions WHERE id=$1 AND active_from <= $2 AND (ends_on IS NULL OR ends_on >= $2))")
        .bind(id).bind(body.day).fetch_one(&mut *tx).await?;
    if !valid {
        return Err(Problem::invalid(
            "request.invalid",
            "Der Anschluss war an diesem Tag nicht aktiv.",
        ));
    }
    let (count,held):(i64,bool)=sqlx::query_as("SELECT
        (SELECT COUNT(*) FROM usage WHERE subscription_id=$1 AND used_on=$2) + COUNT(*),
        COALESCE(bool_or(status='held'),false) FROM mobile_usage WHERE subscription_id=$1 AND used_on=$2")
        .bind(id).bind(body.day).fetch_one(&mut *tx).await?;
    if held {
        return Err(Problem::conflict(
            "mobile.coverage-conflict",
            "Für diesen Tag gibt es noch ungeklärte Nutzungsdaten.",
        ));
    }
    sqlx::query("INSERT INTO mobile_meter_coverage(subscription_id,day,reference,operator,recorded_on,record_count)
        VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
        .bind(id).bind(body.day).bind(&body.reference).bind(c.name).bind(s.today()).bind(count).execute(&mut *tx).await?;
    let same: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM mobile_meter_coverage
        WHERE subscription_id=$1 AND day=$2 AND reference=$3 AND record_count=$4)",
    )
    .bind(id)
    .bind(body.day)
    .bind(body.reference)
    .bind(count)
    .fetch_one(&mut *tx)
    .await?;
    if !same {
        return Err(Problem::conflict(
            "mobile.coverage-conflict",
            "Für diesen Tag liegt bereits ein anderer Beleg vor.",
        ));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn valid_reference(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

// At most 31 calendar days. The operator attests completeness across all feeds;
// an unresolved record invalidates that day even if it arrived after attestation.
async fn contiguous(
    conn: &mut PgConnection,
    id: Uuid,
    period: Period,
    today: Date,
) -> Result<(Option<Date>, Option<Date>), Problem> {
    Ok(sqlx::query_as(
        "WITH bounds AS (SELECT GREATEST(active_from,$2::date) AS lo,LEAST(ends_on,$3::date) AS hi FROM subscriptions WHERE id=$1 AND active_from IS NOT NULL),
         days AS (SELECT lo + offset_days AS day,hi FROM bounds CROSS JOIN LATERAL generate_series(0,hi-lo) AS offset_days),
         assessed AS (SELECT d.day,d.hi,EXISTS(SELECT FROM mobile_meter_coverage c WHERE c.subscription_id=$1 AND c.day=d.day AND c.record_count =
             (SELECT COUNT(*) FROM usage WHERE subscription_id=$1 AND used_on=d.day) +
             (SELECT COUNT(*) FROM mobile_usage WHERE subscription_id=$1 AND used_on=d.day)) AND NOT EXISTS
             (SELECT FROM mobile_usage m WHERE m.subscription_id=$1 AND m.used_on=d.day AND m.status='held') AS complete
             FROM days d),
         continuous AS (SELECT day,hi,bool_and(complete) OVER(ORDER BY day) AS ready FROM assessed)
         SELECT MAX(day) FILTER (WHERE ready),MAX(hi) FROM continuous",
    ).bind(id).bind(period.first_day()).bind(period.last_day().min(today)).fetch_one(conn).await?)
}
