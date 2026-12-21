//! Customer-safe projections of dated subscription facts and network requests.
use super::{AppState, Body, Id};
use crate::problem::Problem;
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use telco_service::auth::{Caller, Role};
use time::Date;
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/selfcare/service", get(service))
        .route("/selfcare/block-requests", get(pending_blocks))
        .route("/selfcare/mailbox/{id}/read", put(read_receipt))
        .route("/selfcare/subscriptions/{id}/blocks/{request}", put(block))
        .route("/selfcare/subscriptions/{id}/facts/{request}", put(fact))
}
pub(super) async fn private_response(
    mut response: axum::response::Response,
) -> axum::response::Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        "private, no-store".parse().unwrap(),
    );
    response
}
fn invalid() -> Problem {
    Problem::invalid(
        "selfcare.invalid",
        "Bitte prüfen Sie Datum, Status und Nachweise.",
    )
}
fn missing() -> Problem {
    Problem::not_found("Kundenbeleg")
}
fn account(c: &Caller) -> Result<Uuid, Problem> {
    if let Role::Customer(id) = c.role {
        Ok(id)
    } else {
        Err(missing())
    }
}
fn conflict() -> Problem {
    Problem::conflict(
        "selfcare.conflict",
        "Die Kennung ist bereits mit einer anderen Eingabe belegt.",
    )
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Block {
    category: String,
    blocked: bool,
}
async fn block(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Result<Path<(Uuid, Uuid)>, axum::extract::rejection::PathRejection>,
    Body(cmd): Body<Block>,
) -> Result<Json<Value>, Problem> {
    let Path((sub, id)) = path.map_err(|_| invalid())?;
    let a = account(&c)?;
    if !matches!(cmd.category.as_str(), "premium" | "international") {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let owned:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM subscriptions s JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 AND c.billing_account_id=$2 AND s.state IN ('active','restricted','terminating'))")
        .bind(sub).bind(a).fetch_one(&mut *tx).await?;
    if !owned {
        return Err(missing());
    }
    sqlx::query("INSERT INTO selective_block_requests(id,subscription,requested_on,category,blocked) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(id).bind(sub).bind(s.today()).bind(&cmd.category).bind(cmd.blocked).execute(&mut *tx).await?;
    let result=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'status','requested','category',category,'blocked',blocked,'date',requested_on) FROM selective_block_requests WHERE id=$1 AND subscription=$2 AND category=$3 AND blocked=$4")
        .bind(id).bind(sub).bind(cmd.category).bind(cmd.blocked).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
    tx.commit().await?;
    Ok(Json(result))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum Fact {
    Notice {
        title: String,
        text: String,
        sender: String,
        dispatch_reference: Option<String>,
    },
    Switch {
        status: String,
    },
    Porting {
        status: String,
    },
    SelectiveBlock {
        request: Uuid,
    },
    Arrears {
        status: String,
        amount_cents: i64,
        disputed_cents: i64,
        reference: String,
    },
    Outage {
        incident: Uuid,
        status: String,
        reported_on: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        observed_at: Option<String>,
        eligible: Option<bool>,
        claimed_cents: Option<i64>,
        monthly_fee_cents: Option<i64>,
        reduction_cents: Option<i64>,
        #[serde(default)]
        approved_cents: Option<i64>,
        #[serde(default)]
        booked_cents: Option<i64>,
        #[serde(default)]
        reference: Option<String>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    #[serde(with = "telco_core::period::date_str")]
    date: Date,
    fact: Fact,
    next_step: Option<String>,
    #[serde(default, with = "telco_core::period::opt_date_str")]
    expected_on: Option<Date>,
}
impl Fact {
    fn authorize(&self, role: Role) -> Result<(), Problem> {
        if role == Role::FaultDesk
            && !matches!(
                self,
                Fact::Outage {
                    observed_at: Some(_),
                    eligible: None,
                    claimed_cents: None,
                    monthly_fee_cents: None,
                    reduction_cents: None,
                    approved_cents: None,
                    booked_cents: None,
                    reference: None,
                    ..
                }
            )
        {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "auth.forbidden",
                "Diese Berechtigung gilt nur für Störungsmeldungen mit Zeitnachweis.",
            ));
        }
        Ok(())
    }

    fn valid(&self, on: Date) -> bool {
        match self {
            Self::Notice {
                title,
                text,
                sender,
                dispatch_reference,
            } => {
                !title.trim().is_empty()
                    && title.len() <= 160
                    && !text.trim().is_empty()
                    && text.len() <= 16_384
                    && !sender.trim().is_empty()
                    && sender.len() <= 128
                    && dispatch_reference
                        .as_ref()
                        .is_none_or(|r| !r.trim().is_empty() && r.len() <= 160)
            }
            Self::Switch { status } | Self::Porting { status } => matches!(
                status.as_str(),
                "requested" | "scheduled" | "delayed" | "completed" | "cancelled"
            ),
            Self::SelectiveBlock { .. } => true,
            Self::Arrears {
                status,
                amount_cents,
                disputed_cents,
                reference,
            } => {
                matches!(status.as_str(), "warned" | "restricted" | "lifted")
                    && *amount_cents >= 0
                    && (0..=*amount_cents).contains(disputed_cents)
                    && !reference.trim().is_empty()
                    && reference.len() <= 128
            }
            Self::Outage {
                status,
                reported_on,
                monthly_fee_cents,
                reduction_cents,
                claimed_cents,
                approved_cents,
                booked_cents,
                reference,
                ..
            } => {
                matches!(status.as_str(), "reported" | "fixed")
                    && telco_core::period::parse_date(reported_on).is_ok_and(|d| d <= on)
                    && [
                        monthly_fee_cents,
                        reduction_cents,
                        claimed_cents,
                        approved_cents,
                        booked_cents,
                    ]
                    .into_iter()
                    .all(|v| v.is_none_or(|n| (0..=99_999_999_999).contains(&n)))
                    && booked_cents.is_none_or(|n| {
                        approved_cents.is_some_and(|a| n <= a)
                            && reference
                                .as_ref()
                                .is_some_and(|j| !j.trim().is_empty() && j.len() <= 128)
                    })
            }
        }
    }
}
async fn fact(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Result<Path<(Uuid, Uuid)>, axum::extract::rejection::PathRejection>,
    Body(r): Body<Report>,
) -> Result<StatusCode, Problem> {
    let Path((sub, id)) = path.map_err(|_| invalid())?;
    r.fact.authorize(c.role)?;
    if r.date > s.today()
        || !r.fact.valid(r.date)
        || r.expected_on.is_some_and(|d| d < r.date)
        || r.next_step.as_ref().is_some_and(|v| {
            v.trim().is_empty() || v.len() > 300 || v.chars().any(char::is_control)
        })
    {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    if let Fact::SelectiveBlock { request } = &r.fact {
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM selective_block_requests WHERE id=$1 AND subscription=$2 AND requested_on<=$3)")
            .bind(request).bind(sub).bind(r.date).fetch_one(&mut *tx).await?;
        if !exists {
            return Err(missing());
        }
    }
    let mut data = json!(r.fact);
    data["source"] = json!(match r.fact {
        Fact::Arrears { .. } => "Rechnungswesen",
        Fact::Notice { .. } => "Kundenservice",
        _ => "Netzbetrieb",
    });
    data["next_step"] = json!(r.next_step);
    data["expected_on"] = json!(r.expected_on.map(|d| d.to_string()));
    if let Fact::Outage {
        incident,
        status,
        reported_on,
        observed_at,
        claimed_cents,
        approved_cents,
        booked_cents,
        reference,
        ..
    } = &r.fact
    {
        super::outages::bind_fact(
            &mut tx,
            sub,
            *incident,
            &c.name,
            observed_at.as_deref(),
            claimed_cents.is_some()
                || approved_cents.is_some()
                || booked_cents.is_some()
                || reference.is_some(),
        )
        .await?;
        if let Some(stamp) = observed_at {
            super::outages::validate_stamp(&mut tx, stamp, r.date, s.clock.instant()).await?;
            if status == "reported" && *reported_on != r.date.to_string() {
                return Err(invalid());
            }
        }
    }
    let kind = data["kind"].as_str().ok_or_else(invalid)?;
    sqlx::query("INSERT INTO service_status_facts(id,subscription,kind,effective_on,data,actor) SELECT $1,id,$3,$4,$5,$6 FROM subscriptions WHERE id=$2 ON CONFLICT DO NOTHING")
        .bind(id).bind(sub).bind(kind).bind(r.date).bind(&data).bind(&c.name).execute(&mut *tx).await?;
    let same:Option<bool>=sqlx::query_scalar("SELECT subscription=$2 AND effective_on=$3 AND data=$4 AND actor=$5 FROM service_status_facts WHERE id=$1")
        .bind(id).bind(sub).bind(r.date).bind(&data).bind(&c.name).fetch_optional(&mut *tx).await?;
    match same {
        None => Err(missing()),
        Some(false) => Err(conflict()),
        Some(true) => {
            if let Fact::Outage {
                incident,
                status,
                reported_on,
                observed_at: Some(stamp),
                ..
            } = &r.fact
            {
                sqlx::query("INSERT INTO outage_observations(id,case_id,status,observed_at,reported_on) VALUES($1,$2,$3,$4::text::timestamptz,$5::text::date) ON CONFLICT DO NOTHING")
                    .bind(id).bind(incident).bind(status).bind(stamp).bind(reported_on).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            Ok(StatusCode::NO_CONTENT)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Queue {
    after: Option<Uuid>,
}
async fn pending_blocks(
    State(s): State<AppState>,
    super::Params(q): super::Params<Queue>,
) -> Result<Json<Value>, Problem> {
    let mut rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'subscription',subscription,'category',category,'blocked',blocked,'date',requested_on) FROM customer_block_status WHERE status='requested' AND ($1::uuid IS NULL OR id>$1) ORDER BY id LIMIT 101")
        .bind(q.after).fetch_all(&s.pool).await?;
    let next = if rows.len() > 100 {
        rows.pop();
        rows.last().map(|row| row["id"].clone())
    } else {
        None
    };
    Ok(Json(json!({"requests":rows,"next":next})))
}

fn outage_summary(v: &mut Value, as_of: Date) {
    let Some(fact) = v.as_object_mut() else {
        return;
    };
    let reported = fact
        .get("reported_on")
        .and_then(Value::as_str)
        .and_then(|s| telco_core::period::parse_date(s).ok());
    let end = if fact.get("status") == Some(&json!("fixed")) {
        fact.get("date")
            .and_then(Value::as_str)
            .and_then(|s| telco_core::period::parse_date(s).ok())
    } else {
        Some(as_of)
    };
    let through = end.and_then(Date::previous_day);
    let estimate = match fact.get("eligible").and_then(Value::as_bool) {
        Some(false) => Some(0),
        Some(true) => reported
            .zip(through)
            .zip(fact.get("monthly_fee_cents").and_then(Value::as_i64))
            .zip(fact.get("reduction_cents").and_then(Value::as_i64))
            .and_then(|(((start, stop), fee), reduction)| {
                telco_core::rules::outage_estimate_cents(start, stop.max(start), fee, reduction)
            }),
        None => None,
    };
    fact.insert("estimate_cents".into(), json!(estimate));
    fact.insert("through".into(), json!(through.map(|d| d.to_string())));
    fact.insert("rule".into(), json!(telco_core::rules::TKG_58_3_OUTAGE.id));
}
async fn service(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
) -> Result<Json<Value>, Problem> {
    let a = account(&c)?;
    let today = s.today();
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let mut rows: Vec<Value> = sqlx::query_scalar(include_str!("selfcare-lines.sql"))
        .bind(a)
        .bind(today)
        .fetch_all(&mut *tx)
        .await?;
    for row in &mut rows {
        if row["outage"]["managed"] != true {
            outage_summary(&mut row["outage"], today);
        }
    }
    let receipts:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',r.id,'type',r.kind,'date',r.date,'status',r.status,'text',r.body,'read_on',m.read_on,'sender',r.sender,'dispatch_reference',r.dispatch_reference,'effective_on',r.effective_on) FROM customer_service_receipts r LEFT JOIN customer_receipt_reads m ON m.account=r.account AND m.receipt=r.id AND m.kind=r.kind AND m.version=r.version WHERE r.account=$1 ORDER BY r.date DESC,r.id DESC")
        .bind(a).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"account":a,"as_of":today.to_string(),"subscriptions":rows,"receipts":receipts,"support":{"email":s.operator.email,"phone":s.operator.phone}}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptFilter {
    kind: String,
    version: Option<String>,
}
async fn read_receipt(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    super::Params(filter): super::Params<ReceiptFilter>,
) -> Result<StatusCode, Problem> {
    let a = account(&c)?;
    let exists: bool = sqlx::query_scalar(
        "WITH source AS (SELECT account,id,kind,version FROM customer_service_receipts WHERE account=$1 AND id=$2 AND kind=$3 AND version=$5),
         marked AS (INSERT INTO customer_receipt_reads (account,receipt,kind,read_on,version)
                    SELECT account,id,kind,$4,version FROM source ON CONFLICT DO NOTHING)
         SELECT EXISTS(SELECT FROM source)",
    )
    .bind(a)
    .bind(id)
    .bind(filter.kind)
    .bind(s.today())
    .bind(filter.version.as_deref().unwrap_or("issued"))
    .fetch_one(&s.pool)
    .await?;
    if !exists {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}
