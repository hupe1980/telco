//! Persist the classified request before sending it. A lost HTTP acknowledgement replays
//! the same billing transaction, including its original accepted/duplicate decisions.
use crate::{
    App,
    classify::{self, Outcome},
    evn,
};
use axum::{
    Extension, Json,
    body::{Body, Bytes},
    extract::{Request, State},
    http::{StatusCode, header},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use std::collections::BTreeMap;
use telco_service::{
    auth::{Caller, Role},
    extract::{BODY_LIMIT, Id},
    problem::Problem,
};
use uuid::Uuid;

fn unavailable() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "voice.delivery-pending",
        "Die Übergabe ist ausstehend. Bitte dieselbe Anfrage wiederholen.",
    )
}
async fn body(req: Request) -> Result<(bool, Bytes), Problem> {
    let media = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(str::trim);
    let json = match media {
        Some(v) if v.eq_ignore_ascii_case("text/csv") => false,
        Some(v) if v.eq_ignore_ascii_case("application/json") => true,
        _ => {
            return Err(Problem::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "request.invalid",
                "Bitte CSV oder JSON senden.",
            ));
        }
    };
    let bytes = axum::body::to_bytes(req.into_body(), BODY_LIMIT)
        .await
        .map_err(|_| {
            Problem::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request.too-large",
                "Importdatei zu groß.",
            )
        })?;
    Ok((json, bytes))
}
pub(crate) async fn import(
    State(s): State<App>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    req: Request,
) -> Result<Json<Value>, Problem> {
    let (json, bytes) = body(req).await?;
    let fingerprint = Sha256::new()
        .chain_update([u8::from(json)])
        .chain_update(&bytes)
        .finalize()
        .to_vec();
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,19))")
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    let previous:Option<(bool,Option<Value>)>=sqlx::query_as("SELECT b.source=$2 AND b.fingerprint=$3, r.receipt FROM voice_batches b LEFT JOIN voice_receipts r ON r.batch=b.id WHERE b.id=$1")
        .bind(id).bind(&c.name).bind(&fingerprint).fetch_optional(&mut *tx).await?;
    match previous {
        Some((false, _)) => {
            return Err(Problem::conflict(
                "voice.batch-conflict",
                "Importkennung bereits belegt.",
            ));
        }
        Some((true, Some(receipt))) => return Ok(Json(receipt)),
        Some((true, None)) => {}
        None => {
            sqlx::query("INSERT INTO voice_batches(id,source,fingerprint,received_on,plan) VALUES($1,$2,$3,$4,$5)")
                .bind(id).bind(&c.name).bind(fingerprint).bind(s.today()).bind(&s.plan.version).execute(&mut *tx).await?;
            prepare(&mut tx, &s, id, &c.name, classify::parse(&bytes, json)?).await?;
        }
    }
    tx.commit().await?;
    deliver(&s, id).await.map(Json)
}

async fn prepare(
    tx: &mut Transaction<'_, Postgres>,
    s: &App,
    id: Uuid,
    source: &str,
    rows: Vec<Option<classify::Record>>,
) -> Result<(), Problem> {
    evn::begin_capture(tx).await?;
    let mut classified = Vec::new();
    let mut outcomes = Vec::new();
    for (n, record) in rows.into_iter().enumerate() {
        let row = i32::try_from(n + 1).expect("bounded import");
        let Some(record) = record else {
            outcomes.push(classify::malformed(row));
            continue;
        };
        match classify::classify(&record, &s.plan, source, row) {
            Ok(r) => {
                evn::stage(
                    tx,
                    s,
                    id,
                    row,
                    evn::Candidate {
                        subscription: r.subscription,
                        meter: &r.id,
                        answered_at: &record.answered_at,
                        seconds: record.seconds,
                        raw_destination: &r.destination.to_string(),
                    },
                )
                .await?;
                classified.push(r);
            }
            Err(o) => outcomes.push(o),
        }
    }
    sqlx::query("INSERT INTO voice_pending(batch,classified,outcomes) VALUES($1,$2,$3)")
        .bind(id)
        .bind(json!(classified))
        .bind(json!(outcomes))
        .execute(&mut **tx)
        .await?;
    Ok(())
}
#[derive(Deserialize)]
struct Results {
    rows: Vec<Outcome>,
}
async fn handoff(s: &App, id: Uuid, source: &str, rows: &Value) -> Result<Vec<Outcome>, Problem> {
    let inputs = rows.as_array().ok_or_else(unavailable)?;
    if inputs.is_empty() {
        return Ok(vec![]);
    }
    let res = s
        .client
        .put(format!("{}/classified-voice-batches/{id}", s.billd_url))
        .bearer_auth(&s.token)
        .json(&json!({"source":source,"rows":rows}))
        .send()
        .await
        .map_err(|_| unavailable())?;
    if !res.status().is_success() {
        return Err(unavailable());
    }
    let bytes = axum::body::to_bytes(Body::new(reqwest::Body::from(res)), 512 * 1024)
        .await
        .map_err(|_| unavailable())?;
    let Results { mut rows } = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    if inputs.len() != rows.len() {
        return Err(unavailable());
    }
    for (input, outcome) in inputs.iter().zip(&mut rows) {
        if input["row"].as_i64() != Some(i64::from(outcome.row)) {
            return Err(unavailable());
        }
        // Publish only the fixed vocabulary. A misconfigured upstream must never echo traffic data.
        let reason = match (&*outcome.status, &*outcome.reason) {
            ("accepted", _) => "Zur Abrechnung übernommen",
            ("reconciliation", _) => "Zur Online-Abstimmung übernommen",
            ("duplicate", _) => "Bereits übernommen",
            ("held", "Zeitraum bereits abgerechnet") => "Zeitraum bereits abgerechnet",
            ("held", "Anschluss unbekannt") => "Anschluss unbekannt",
            ("held", "Über die Prepaid-Nutzungsschnittstelle einliefern") => {
                "Über die Prepaid-Nutzungsschnittstelle einliefern"
            }
            ("held", "Leistungstag liegt in der Zukunft") => "Leistungstag liegt in der Zukunft",
            ("held", _) => "Anschluss oder Abrechnungszeitraum ungeklärt",
            ("rejected", _) => "Gesprächskennung mit abweichenden Daten",
            _ => return Err(unavailable()),
        };
        outcome.reason = reason.into();
    }
    Ok(rows)
}

async fn deliver(s: &App, id: Uuid) -> Result<Value, Problem> {
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let pending:Option<(String,time::Date,String,Value,Value)>=sqlx::query_as(
        "SELECT b.source,b.received_on,b.plan,p.classified,p.outcomes FROM voice_pending p JOIN voice_batches b ON b.id=p.batch WHERE p.batch=$1 FOR UPDATE OF p"
    ).bind(id).fetch_optional(&mut *tx).await?;
    let Some((source, day, plan, classified, local)) = pending else {
        return sqlx::query_scalar("SELECT receipt FROM voice_receipts WHERE batch=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(Into::into);
    };
    let mut rows: Vec<Outcome> = serde_json::from_value(local).map_err(|_| unavailable())?;
    match handoff(s, id, &source, &classified).await {
        Ok(accepted) => rows.extend(accepted),
        Err(e) => {
            sqlx::query("UPDATE voice_pending SET retry_order=DEFAULT WHERE batch=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Err(e);
        }
    }
    rows.sort_by_key(|v| v.row);
    let mut counts = BTreeMap::new();
    let mut accepted = Vec::new();
    for r in &rows {
        *counts.entry(&r.status).or_insert(0usize) += 1;
        if r.status == "accepted" {
            accepted.push(r.row);
        }
    }
    evn::finish(&mut tx, id, &accepted).await?;
    let receipt = json!({"id":id,"source":source,"received_on":day.to_string(),"plan":plan,"counts":counts,"rows":rows});
    sqlx::query("INSERT INTO voice_receipts(batch,receipt) VALUES ($1,$2)")
        .bind(id)
        .bind(&receipt)
        .execute(&mut *tx)
        .await?;
    telco_service::facts::record(
        &mut tx,
        telco_service::facts::Change {
            subject: format!("voice-batch/{id}"),
            kind: "batch-reconciled",
            business_date: s.today(),
            effective_on: None,
            actor: "mediation",
            event: telco_events::Payload::of(&telco_events::usage::BatchReconciled { id }),
            dedup: None,
        },
    )
    .await?;
    sqlx::query("DELETE FROM voice_pending WHERE batch=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(receipt)
}
pub async fn retry_one(s: &App) -> Result<(), Problem> {
    let id:Option<Uuid>=sqlx::query_scalar("UPDATE voice_pending SET retry_order=DEFAULT WHERE batch=(SELECT batch FROM voice_pending ORDER BY retry_order LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING batch").fetch_optional(&s.pool).await?;
    if let Some(id) = id {
        deliver(s, id).await?;
    }
    Ok(())
}

pub(crate) async fn receipt(
    State(s): State<App>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Json<Value>, Problem> {
    let row:Option<(Option<Value>,)>=sqlx::query_as("SELECT r.receipt FROM voice_batches b LEFT JOIN voice_receipts r ON r.batch=b.id WHERE b.id=$1 AND ($2 OR b.source=$3)")
        .bind(id).bind(matches!(c.role,Role::Operator|Role::Read)).bind(c.name).fetch_optional(&s.pool).await?;
    row.ok_or_else(|| Problem::not_found("Import"))?
        .0
        .map(Json)
        .ok_or_else(unavailable)
}
pub(crate) async fn list(
    State(s): State<App>,
    Extension(c): Extension<Caller>,
) -> Result<Json<Vec<Value>>, Problem> {
    Ok(Json(sqlx::query_scalar("SELECT r.receipt - 'rows' FROM voice_receipts r JOIN voice_batches b ON r.batch=b.id WHERE $1 OR b.source=$2 ORDER BY b.sequence DESC LIMIT 50")
        .bind(matches!(c.role,Role::Operator|Role::Read)).bind(c.name).fetch_all(&s.pool).await?))
}
