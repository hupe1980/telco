//! A proposed remedy freezes its evidence. A named reviewer authorizes that exact effect.
mod delivery;
mod evidence;
pub mod mcp;
use crate::AppState;
use axum::{
    Extension, Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, put},
};
pub use delivery::deliver;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use telco_service::{
    auth::{Caller, Role},
    extract::{Body, Id, Params},
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/agent/proposals", get(list).post(create))
        .route("/agent/proposals/{id}", get(get_one))
        .route("/agent/proposals/{id}/decision", put(decide))
        .route("/agent/dispatches", get(delivery::dispatches))
        .route("/agent/dispatches/{id}/ack", put(delivery::ack))
        .route_layer(axum::middleware::map_response(private))
}

async fn private(mut response: axum::response::Response) -> axum::response::Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum Action {
    Credit {
        bill: Uuid,
        line: i32,
        amount_cents: i64,
    },
    PlanSwitch {
        subscription: Uuid,
        plan: String,
        #[serde(with = "telco_core::period::date_str")]
        from: Date,
    },
    DisputeAnswer {
        answer_id: Uuid,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: Uuid,
    contact_id: Uuid,
    account: Uuid,
    reason: String,
    action: Action,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Review {
    decision: Choice,
    reason: String,
    #[serde(default)]
    consent_reference: Option<String>,
}
#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Choice {
    Approve,
    Reject,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    before: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewPage {
    before: Option<Uuid>,
    #[serde(default)]
    pending_only: bool,
}

fn forbidden() -> Problem {
    Problem::new(
        StatusCode::FORBIDDEN,
        "auth.forbidden",
        "Für diese Aktion fehlt die Berechtigung.",
    )
}
fn missing() -> Problem {
    Problem::not_found("Vorschlag")
}
fn invalid() -> Problem {
    Problem::invalid(
        "agent.invalid",
        "Begründung, Betrag, Termin oder Nachweis ungültig.",
    )
}
fn stale() -> Problem {
    Problem::conflict(
        "agent.stale",
        "Die Entscheidungsgrundlage hat sich geändert. Bitte einen neuen Vorschlag erstellen.",
    )
}
fn unavailable() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "agent.unavailable",
        "Die Entscheidungsgrundlage ist vorübergehend nicht erreichbar.",
    )
}
fn valid_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn scope(c: &Caller) -> Result<Option<Uuid>, Problem> {
    match c.role {
        Role::Operator | Role::Reviewer => Ok(None),
        Role::Proposer(a) => Ok(Some(a)),
        _ => Err(forbidden()),
    }
}
fn payment(s: &AppState) -> Result<&crate::ledger::Handle, Problem> {
    s.ledger.as_deref().ok_or_else(unavailable)
}

async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Body(req): Body<Request>,
) -> Result<Json<Value>, Problem> {
    submit(&s, &c, req).await.map(Json)
}
async fn submit(s: &AppState, c: &Caller, req: Request) -> Result<Value, Problem> {
    if !matches!(c.role, Role::Operator | Role::Proposer(_))
        || scope(c)?.is_some_and(|a| a != req.account)
    {
        return Err(forbidden());
    }
    if !valid_text(&req.reason, 1000) {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,14))")
        .bind(req.id.to_string())
        .execute(&mut *tx)
        .await?;
    if let Some(prior) = row(&mut tx, req.id, Some(req.account)).await? {
        if prior["proposer"] == c.name
            && prior["contact_id"] == json!(req.contact_id)
            && prior["reason"] == req.reason
            && prior["action"] == json!(req.action)
        {
            return Ok(review_status(prior, &s.today().to_string()));
        }
        return Err(Problem::conflict(
            "agent.proposal-conflict",
            "Vorschlagskennung bereits vergeben.",
        ));
    }
    crate::contacts::handoff(&mut tx, req.contact_id, req.account).await?;
    let facts = evidence::read(s, &mut tx, &req.action, req.account, req.contact_id).await?;
    sqlx::query("INSERT INTO agent_proposals(id,account,contact_id,action,reason,proposer,evidence,created_on,expires_on,status) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$8::date+7,'pending') ON CONFLICT DO NOTHING")
    .bind(req.id).bind(req.account).bind(req.contact_id).bind(json!(req.action)).bind(req.reason).bind(&c.name).bind(facts).bind(s.today()).execute(&mut *tx).await?;
    let v = row(&mut tx, req.id, Some(req.account))
        .await?
        .ok_or_else(missing)?;
    tx.commit().await?;
    Ok(v)
}
async fn row(
    conn: &mut PgConnection,
    id: Uuid,
    account: Option<Uuid>,
) -> Result<Option<Value>, Problem> {
    Ok(sqlx::query_scalar("SELECT (to_jsonb(p)-'retry_at') || jsonb_build_object('decision_reason',decision->'reason') FROM agent_proposals p WHERE id=$1 AND ($2::uuid IS NULL OR account=$2) FOR UPDATE")
        .bind(id).bind(account).fetch_optional(conn).await?)
}
async fn get_one(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Json<Value>, Problem> {
    let mut conn = s.pool.acquire().await?;
    let proposal = row(&mut conn, id, scope(&c)?).await?.ok_or_else(missing)?;
    Ok(Json(review_status(proposal, &s.today().to_string())))
}

// Between the business date changing and the delivery worker sweeping expired proposals,
// reviewers should already see the status that a decision would return.
fn review_status(mut proposal: Value, today: &str) -> Value {
    if proposal["status"] == "pending" && proposal["expires_on"].as_str().is_some_and(|d| d < today)
    {
        proposal["status"] = json!("expired");
    }
    proposal
}
async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Params(page): Params<ReviewPage>,
) -> Result<Json<Vec<Value>>, Problem> {
    let today = s.today();
    let proposals = sqlx::query_scalar(
        "SELECT (to_jsonb(p)-'retry_at') || jsonb_build_object('decision_reason',decision->'reason')
         FROM agent_proposals p
         WHERE ($1::uuid IS NULL OR account=$1)
           AND (NOT $3 OR (status='pending' AND expires_on >= $4))
           AND ($2::uuid IS NULL OR (created_on,id) < (
             SELECT created_on,id FROM agent_proposals cursor
             WHERE cursor.id=$2 AND ($1::uuid IS NULL OR cursor.account=$1)))
         ORDER BY created_on DESC,id DESC LIMIT 100",
    )
    .bind(scope(&c)?)
    .bind(page.before)
    .bind(page.pending_only)
    .bind(today)
    .fetch_all(&s.pool)
    .await?;
    let today = today.to_string();
    Ok(Json(
        proposals
            .into_iter()
            .map(|p| review_status(p, &today))
            .collect(),
    ))
}
async fn decide(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(d): Body<Review>,
) -> Result<Json<Value>, Problem> {
    if c.role != Role::Reviewer || c.name == "development" {
        return Err(forbidden());
    }
    if !valid_text(&d.reason, 1000)
        || d.consent_reference
            .as_ref()
            .is_some_and(|v| !valid_text(v, 256))
    {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let prior = row(&mut tx, id, None).await?.ok_or_else(missing)?;
    if prior["proposer"] == c.name {
        return Err(forbidden());
    }
    if !prior["decision"].is_null() {
        if prior["decider"] != c.name || prior["decision"] != json!(d) {
            return Err(Problem::conflict(
                "agent.already-decided",
                "Der Vorschlag wurde bereits entschieden.",
            ));
        }
        return Ok(Json(prior));
    }
    let req: Request = request(&prior)?;
    let today = s.today();
    let prior = review_status(prior, &today.to_string());
    let status = if prior["status"] == "expired" {
        "expired"
    } else if d.decision == Choice::Reject {
        "rejected"
    } else {
        if matches!(&req.action, Action::PlanSwitch { .. }) && d.consent_reference.is_none() {
            return Err(invalid());
        }
        match evidence::read(&s, &mut tx, &req.action, req.account, req.contact_id).await {
            Ok(facts) if facts == prior["evidence"] => "approved",
            Ok(_) => "stale",
            Err(p) if matches!(p.status().as_u16(), 404 | 409 | 422) => "stale",
            Err(p) => return Err(p),
        }
    };
    crate::contacts::decided(&mut tx, req.contact_id, req.account).await?;
    sqlx::query(
        "UPDATE agent_proposals SET status=$2,decision=$3,decider=$4,decided_on=$5 WHERE id=$1",
    )
    .bind(id)
    .bind(status)
    .bind(json!(d))
    .bind(&c.name)
    .bind(today)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if status == "approved" {
        delivery::attempt(&s, Some(id)).await?;
    }
    get_one(State(s), Extension(c), Id(id)).await
}
fn request(v: &Value) -> Result<Request, Problem> {
    serde_json::from_value(json!({"id":v["id"],"account":v["account"],"contact_id":v["contact_id"],"reason":v["reason"],"action":v["action"]})).map_err(|_|invalid())
}
