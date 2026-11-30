use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::Value;
use telco_core::bill::Composed;
use telco_core::period::Period;

use super::{AppState, Body, Id, Params};
use crate::billing::{self, Balance, BillRow, CreditNoteRequest, UsageBatch, UsageReceipt};
use crate::books::Listed;
use crate::problem::Problem;

pub async fn usage(
    State(s): State<AppState>,
    axum::Extension(c): axum::Extension<telco_service::auth::Caller>,
    Body(b): Body<UsageBatch>,
) -> Result<Json<UsageReceipt>, Problem> {
    Ok(Json(
        billing::record_usage(&s.pool, &s.books, s.today(), b, &c.name).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodQuery {
    period: Option<Period>,
}

/// The bill the next seal would produce: by default next month's.
pub async fn open_bill(
    State(s): State<AppState>,
    Id(id): Id,
    Params(q): Params<PeriodQuery>,
) -> Result<Json<Composed>, Problem> {
    let period = q
        .period
        .unwrap_or_else(|| Period::containing(s.today()).next());
    Ok(Json(
        billing::open_bill(&s.pool, &s.books, id, period).await?,
    ))
}

pub async fn bills(State(s): State<AppState>, Id(id): Id) -> Result<Json<Vec<BillRow>>, Problem> {
    Ok(Json(billing::bills_of(&s.pool, id).await?))
}

pub async fn bill(State(s): State<AppState>, Id(id): Id) -> Result<Json<BillRow>, Problem> {
    Ok(Json(billing::bill(&s.pool, id).await?))
}

pub async fn investigation(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<impl axum::response::IntoResponse, Problem> {
    let evidence: Value = sqlx::query_scalar(include_str!("investigation.sql"))
        .bind(id)
        .bind(&s.books.investigation_books)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| Problem::not_found("Rechnung"))?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(evidence),
    ))
}

pub async fn credit_note(
    State(s): State<AppState>,
    Id(id): Id,
    Body(r): Body<CreditNoteRequest>,
) -> Result<(StatusCode, Json<BillRow>), Problem> {
    Ok((
        StatusCode::CREATED,
        Json(billing::credit_note(&s.pool, &s.issuer, s.today(), id, r).await?),
    ))
}

pub async fn balance(State(s): State<AppState>, Id(id): Id) -> Result<Json<Balance>, Problem> {
    let ledger = s.ledger.as_ref().ok_or_else(|| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ledger.unavailable",
            "no ledger is configured",
        )
    })?;
    Ok(Json(billing::balance(ledger, id, s.today()).await?))
}

pub async fn price_books(State(s): State<AppState>) -> Json<Vec<Listed>> {
    Json(s.books.list())
}

/// The months of an account that wait, with the field that fixes each.
pub async fn holds(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<billing::Hold>>, Problem> {
    Ok(Json(billing::holds(&s.pool, id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldQuery {
    after: Option<i64>,
}

/// A page of open holds for the Desk inbox.
pub async fn open_holds(
    State(s): State<AppState>,
    Params(q): Params<HoldQuery>,
) -> Result<Json<telco_service::page::Page<billing::OpenHold>>, Problem> {
    if q.after.is_some_and(|id| id <= 0) {
        return Err(Problem::invalid(
            "request.invalid",
            "Ungültiger Listencursor.",
        ));
    }
    Ok(Json(billing::open_holds(&s.pool, q.after).await?))
}

/// One loaded book: plans with their regular month, golden tests run now.
pub async fn price_book(
    State(s): State<AppState>,
    axum::extract::Path(reference): axum::extract::Path<String>,
) -> Result<Json<crate::books::BookView>, Problem> {
    let book = s
        .books
        .get(&reference)
        .ok_or_else(|| Problem::not_found("price book"))?;
    Ok(Json(crate::books::view(book)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteQuery {
    plan: String,
    #[serde(default, with = "telco_core::period::opt_date_str")]
    start: Option<time::Date>,
}

/// What a plan will cost from a day (default: today): `GET /quote?plan=book@version/plan`.
pub async fn quote(
    State(s): State<AppState>,
    Params(q): Params<QuoteQuery>,
) -> Result<Json<telco_core::quote::Quote>, Problem> {
    Ok(Json(billing::quote(
        &s.books,
        &q.plan,
        q.start.unwrap_or_else(|| s.today()),
    )?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffQuery {
    old: String,
    new: String,
}

/// What `new` does to the bills against `old`: the pure diff, as `telco price diff`.
pub async fn price_book_diff(
    State(s): State<AppState>,
    Params(q): Params<DiffQuery>,
) -> Result<Json<telco_core::diff::BookDiff>, Problem> {
    let (Some(old), Some(new)) = (s.books.get(&q.old), s.books.get(&q.new)) else {
        return Err(Problem::not_found("price book"));
    };
    Ok(Json(telco_core::diff::books(old, new)))
}

/// An invoice's frozen rating case, addressed by number or UUID.
pub async fn replay(
    State(s): State<AppState>,
    axum::extract::Path(reference): axum::extract::Path<String>,
) -> Result<impl axum::response::IntoResponse, Problem> {
    let id = reference.parse::<uuid::Uuid>().ok();
    let row: Option<(String, time::Date, Option<serde_json::Value>, serde_json::Value)> = sqlx::query_as(
        "SELECT b.number, b.sealed_on, r.facts,
                jsonb_build_object('period', b.content->'period', 'prices', b.content->'prices',
                                   'charges', b.content->'charges', 'totals', b.content->'totals')
         FROM bills b JOIN bill_replays marker ON marker.bill_id=b.id LEFT JOIN available_bill_replays r ON r.bill_id = b.id
         WHERE b.number = $1 OR b.id = $2",
    )
    .bind(reference)
    .bind(id)
    .fetch_optional(&s.pool)
    .await?;
    let (number, day, facts, expected) = row.ok_or_else(|| {
        Problem::new(
            StatusCode::NOT_FOUND,
            "not-found",
            "Kein Prüffall zu dieser Rechnung vorhanden.",
        )
    })?;
    let facts = facts.ok_or_else(super::expired_replay)?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(serde_json::json!({
            "format": telco_core::replay::Format::V1, "number": number, "sealed_on": telco_core::period::iso(day), "facts": facts, "expected": expected
        })),
    ))
}
