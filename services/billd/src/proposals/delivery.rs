use super::{
    Action, AppState, Body, Caller, Extension, Id, Json, Params, Problem, Role, State, evidence,
    forbidden, invalid, missing, request, row, valid_text,
};
use crate::chargingd::Refused;
use crate::handoff::alone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use telco_service::remedy::Switch;
use uuid::Uuid;

pub async fn deliver(s: &AppState) -> Result<(), Problem> {
    sqlx::query(
        "UPDATE agent_proposals SET status='expired' WHERE status='pending' AND expires_on<$1",
    )
    .bind(s.today())
    .execute(&s.pool)
    .await?;
    attempt(s, None).await
}

pub(super) async fn attempt(s: &AppState, id: Option<Uuid>) -> Result<(), Problem> {
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let Some(v):Option<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM agent_proposals p WHERE status='approved' AND action->>'kind'!='dispute-answer' AND ($1::uuid IS NULL OR id=$1) AND retry_at<=clock_timestamp() ORDER BY retry_at,id LIMIT 1 FOR UPDATE SKIP LOCKED").bind(id).fetch_optional(&mut *tx).await? else{return Ok(());};
    let req = request(&v)?;
    let reviewer = v["decider"].as_str().ok_or_else(invalid)?.to_owned();
    let result = match req.action {
        Action::Credit {
            bill,
            line,
            amount_cents,
        } => {
            alone::lock(&mut tx, req.account).await?;
            let facts = &v["evidence"];
            match alone::creditable(&mut tx, req.account, bill, line).await? {
                Some(on) if json!(on.cents()) == facts["remaining_line_cents"] => {
                    let credit = alone::Credit {
                        id: req.id,
                        account: req.account,
                        cents: amount_cents,
                        evidence: &crate::billing::sha256_hex(facts),
                    };
                    let source = &s.hub.source;
                    let reference = alone::credit(&mut tx, source, &credit, &on, s.today()).await?;
                    Ok(json!({"id":req.id,"reference":reference}))
                }
                _ => Err(Refused {
                    transient: false,
                    conflict: false,
                    message: "Die Position wurde inzwischen anders berechnet oder gutgeschrieben."
                        .into(),
                }),
            }
        }
        Action::PlanSwitch {
            subscription,
            from,
            plan,
        } => {
            let target: telco_core::quote::PlanRef = plan.parse()?;
            let published_book_hash = s
                .books
                .get(&target.book_reference())
                .map(|b| b.hash().to_owned());
            let cmd = Switch {
                reviewed_book_hash: v["evidence"]["book_hash"]
                    .as_str()
                    .ok_or_else(invalid)?
                    .to_owned(),
                published_book_hash,
                id: req.id,
                account: req.account,
                subscription,
                current: v["evidence"]["current"].clone(),
                plan,
                from,
                reviewer,
                consent_reference: v["decision"]["consent_reference"]
                    .as_str()
                    .ok_or_else(invalid)?
                    .to_owned(),
            };
            s.source.change_plan(&cmd).await
        }
        Action::DisputeAnswer { .. } => return Ok(()),
    };
    match result {
        Ok(receipt) => {
            sqlx::query("UPDATE agent_proposals SET status='completed',receipt=$2 WHERE id=$1")
                .bind(req.id)
                .bind(receipt)
                .execute(&mut *tx)
                .await?;
        }
        Err(e) if e.transient => {
            sqlx::query("UPDATE agent_proposals SET retry_at=clock_timestamp()+interval '10 seconds' WHERE id=$1").bind(req.id).execute(&mut *tx).await?;
        }
        Err(e) => {
            sqlx::query("UPDATE agent_proposals SET status='stale',receipt=$2 WHERE id=$1")
                .bind(req.id)
                .bind(json!({"detail":e.message}))
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn dispatches(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Params(page): Params<super::Page>,
) -> Result<Json<Vec<Value>>, Problem> {
    if c.role != Role::ReplyDelivery {
        return Err(forbidden());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let pending:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM agent_proposals p WHERE status='approved' AND action->>'kind'='dispute-answer' AND ($1::uuid IS NULL OR id<$1) ORDER BY id DESC LIMIT 100 FOR UPDATE SKIP LOCKED")
        .bind(page.before).fetch_all(&mut *tx).await?;
    let mut ready = Vec::new();
    for v in pending {
        let req = request(&v)?;
        if v["handed_off_on"].is_null() {
            match evidence::read(&s, &mut tx, &req.action, req.account, req.contact_id).await {
                Ok(current) if current == v["evidence"] => {}
                Err(e) if !matches!(e.status().as_u16(), 404 | 409 | 422) => {
                    return Err(e);
                }
                _ => {
                    sqlx::query("UPDATE agent_proposals SET status='stale' WHERE id=$1")
                        .bind(req.id)
                        .execute(&mut *tx)
                        .await?;
                    continue;
                }
            }
            sqlx::query("UPDATE agent_proposals SET handed_off_on=$2 WHERE id=$1")
                .bind(req.id)
                .bind(s.today())
                .execute(&mut *tx)
                .await?;
        }
        ready.push(json!({"id":req.id,"case":req.contact_id,"recipient":v["evidence"]["recipient"],"answer":v["evidence"]["answer"]}));
    }
    tx.commit().await?;
    Ok(Json(ready))
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ack {
    outcome: Outcome,
    recipient: String,
    reference: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Sent,
    Failed,
}
pub(super) async fn ack(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(a): Body<Ack>,
) -> Result<Json<Value>, Problem> {
    if c.role != Role::ReplyDelivery {
        return Err(forbidden());
    }
    if !valid_text(&a.reference, 256) {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let v = row(&mut tx, id, None).await?.ok_or_else(missing)?;
    if v["action"]["kind"] != "dispute-answer"
        || v["handed_off_on"].is_null()
        || v["evidence"]["recipient"] != a.recipient
    {
        return Err(super::stale());
    }
    let receipt =
        json!({"outcome":a.outcome,"recipient":a.recipient,"reference":a.reference,"actor":c.name});
    if v["status"] != "approved" {
        if receipt == v["receipt"] {
            return Ok(Json(receipt));
        }
        return Err(super::stale());
    }
    let status = match a.outcome {
        Outcome::Sent => "completed",
        Outcome::Failed => "failed",
    };
    sqlx::query("UPDATE agent_proposals SET status=$2,receipt=$3 WHERE id=$1")
        .bind(id)
        .bind(status)
        .bind(&receipt)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(receipt))
}
