use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use telco::bill::Composed;
use telco::period::Period;

use super::{AppState, Body, Id, Params};
use crate::billing::{self, Balance, BillRow, CreditNoteRequest, UsageBatch, UsageReceipt};
use crate::books::Listed;
use crate::problem::Problem;

pub async fn usage(
    State(s): State<AppState>,
    Body(b): Body<UsageBatch>,
) -> Result<Json<UsageReceipt>, Problem> {
    Ok(Json(billing::record_usage(&s.pool, s.today(), b).await?))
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

/// Every open hold, for the Desk's Eingang.
pub async fn open_holds(
    State(s): State<AppState>,
) -> Result<Json<Vec<billing::OpenHold>>, Problem> {
    Ok(Json(billing::open_holds(&s.pool).await?))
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
    #[serde(default, with = "telco::period::opt_date_str")]
    start: Option<time::Date>,
}

/// What a plan will cost from a day (default: today): `GET /quote?plan=book@version/plan`.
pub async fn quote(
    State(s): State<AppState>,
    Params(q): Params<QuoteQuery>,
) -> Result<Json<telco::quote::Quote>, Problem> {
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
) -> Result<Json<telco::diff::BookDiff>, Problem> {
    let (Some(old), Some(new)) = (s.books.get(&q.old), s.books.get(&q.new)) else {
        return Err(Problem::not_found("price book"));
    };
    Ok(Json(telco::diff::books(old, new)))
}
