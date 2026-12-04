use super::{account, invalid, missing};
use crate::AppState;
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::Value;
use telco_service::extract::Params;
use telco_service::{
    auth::Caller,
    extract::{Body, Id},
    problem::Problem,
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Message {
    line: i32,
    reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Answer {
    answer: String,
    remedy_bill: Option<Uuid>,
}
fn prose(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 2000
}

const SELECT: &str="SELECT jsonb_build_object('id',o.id,'bill',o.bill,'line',o.line,'reason',o.reason,'received_on',o.received_on,
    'status',CASE WHEN a.objection IS NULL THEN 'received' ELSE 'answered' END,'answer',a.answer,'remedy_bill',a.remedy_bill,'answered_on',a.answered_on,'read_on',r.read_on,
    'amount',b.content->'totals'->'lines'->o.line->>'amount','currency','EUR','prices',b.prices)
    FROM bill_objections o JOIN bills b ON b.id=o.bill LEFT JOIN bill_objection_answers a ON a.objection=o.id
    LEFT JOIN bill_mail_reads r ON r.document=o.id AND r.account=b.billing_account_id AND r.version=CASE WHEN a.objection IS NULL THEN 'received' ELSE 'answered' END";
pub(super) async fn list(s: &AppState, account: Option<Uuid>) -> Result<Vec<Value>, Problem> {
    let q = format!(
        "{SELECT} WHERE ($1::uuid IS NULL OR b.billing_account_id=$1) ORDER BY o.received_on DESC,o.id DESC"
    );
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(q))
        .bind(account)
        .fetch_all(&s.pool)
        .await?)
}
pub(super) async fn queue(State(s): State<AppState>) -> Result<Json<Vec<Value>>, Problem> {
    Ok(Json(list(&s, None).await?))
}
pub(super) async fn submit(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Path((bill, id)): Path<(Uuid, Uuid)>,
    Body(input): Body<Message>,
) -> Result<Json<Value>, Problem> {
    if input.line < 0 || !prose(&input.reason) {
        return Err(invalid());
    }
    let owner = account(&c)?;
    let lines: i32=sqlx::query_scalar("SELECT jsonb_array_length(content->'totals'->'lines') FROM bills WHERE id=$1 AND billing_account_id=$2 AND kind <> 'credit-note'")
        .bind(bill).bind(owner).fetch_optional(&s.pool).await?.ok_or_else(missing)?;
    if input.line >= lines {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("INSERT INTO bill_objections(id,bill,line,reason,received_on) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(id).bind(bill).bind(input.line).bind(input.reason.trim()).bind(s.today()).execute(&mut *tx).await?;
    let q = format!("{SELECT} WHERE o.id=$1 AND o.bill=$2 AND o.line=$3 AND o.reason=$4");
    let receipt = sqlx::query_scalar(sqlx::AssertSqlSafe(q))
        .bind(id)
        .bind(bill)
        .bind(input.line)
        .bind(input.reason.trim())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(conflict)?;
    tx.commit().await?;
    Ok(Json(receipt))
}
fn conflict() -> Problem {
    Problem::conflict(
        "selfcare.conflict",
        "Der gespeicherte Beleg gehört zu einer anderen Eingabe.",
    )
}
pub(super) async fn answer(
    State(s): State<AppState>,
    Id(id): Id,
    Body(input): Body<Answer>,
) -> Result<StatusCode, Problem> {
    if !prose(&input.answer) {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let original: Uuid = sqlx::query_scalar("SELECT bill FROM bill_objections WHERE id=$1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(missing)?;
    if let Some(remedy) = input.remedy_bill {
        let linked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM bills credit JOIN bills original ON original.id=credit.cites WHERE credit.id=$1 AND credit.cites=$2 AND credit.kind='credit-note' AND credit.billing_account_id=original.billing_account_id)")
            .bind(remedy).bind(original).fetch_one(&mut *tx).await?;
        if !linked {
            return Err(invalid());
        }
    }
    sqlx::query("INSERT INTO bill_objection_answers(objection,answer,answered_on,remedy_bill) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
        .bind(id).bind(input.answer.trim()).bind(s.today()).bind(input.remedy_bill).execute(&mut *tx).await?;
    let (answer, remedy): (String, Option<Uuid>) =
        sqlx::query_as("SELECT answer,remedy_bill FROM bill_objection_answers WHERE objection=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if answer != input.answer.trim() || remedy != input.remedy_bill {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
pub(super) struct Version {
    version: Option<String>,
}
pub(super) async fn read(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Params(q): Params<Version>,
) -> Result<StatusCode, Problem> {
    let owner = account(&c)?;
    let version = q.version.as_deref().unwrap_or("issued");
    if !matches!(version, "issued" | "received" | "answered") {
        return Err(invalid());
    }
    let can_read:bool=sqlx::query_scalar("SELECT ($3='issued' AND EXISTS(SELECT FROM bills WHERE id=$1 AND billing_account_id=$2)) OR EXISTS(
        SELECT FROM bill_objections o JOIN bills b ON o.bill=b.id WHERE o.id=$1 AND b.billing_account_id=$2
        AND ($3='received' OR ($3='answered' AND EXISTS(SELECT FROM bill_objection_answers WHERE objection=o.id))))")
        .bind(id).bind(owner).bind(version).fetch_one(&s.pool).await?;
    if !can_read {
        return Err(missing());
    }
    sqlx::query("INSERT INTO bill_mail_reads(account,document,version,read_on) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
        .bind(owner).bind(id).bind(version).bind(s.today()).execute(&s.pool).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resolution {
    reference: String,
}

/// Attest final resolution (including withdrawal) independently of the first answer.
pub(super) async fn resolve(
    State(s): State<AppState>,
    Id(id): Id,
    Body(proof): Body<Resolution>,
) -> Result<StatusCode, Problem> {
    if proof.reference.trim().is_empty()
        || proof.reference.len() > 256
        || proof.reference.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query(
        "INSERT INTO bill_objection_resolutions(objection, reference, resolved_on)
        SELECT id,$2,$3 FROM bill_objections WHERE id=$1 ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&proof.reference)
    .bind(s.today())
    .execute(&mut *tx)
    .await?;
    let previous: String =
        sqlx::query_scalar("SELECT reference FROM bill_objection_resolutions WHERE objection=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(missing)?;
    if proof.reference != previous {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
