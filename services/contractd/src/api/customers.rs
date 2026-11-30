use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use uuid::Uuid;

use super::{AppState, Body, Id};
use crate::problem::Problem;
use crate::store::{self, BillingAccount, Customer, NewAccount, NewCustomer};

pub async fn create(
    State(s): State<AppState>,
    Body(n): Body<NewCustomer>,
) -> Result<(StatusCode, Json<Customer>), Problem> {
    Ok((
        StatusCode::CREATED,
        Json(store::create_customer(&s.pool, s.today(), n).await?),
    ))
}

pub async fn get(State(s): State<AppState>, Id(id): Id) -> Result<Json<Customer>, Problem> {
    Ok(Json(store::customer(&s.pool, id).await?))
}

pub async fn create_account(
    State(s): State<AppState>,
    Body(n): Body<NewAccount>,
) -> Result<(StatusCode, Json<BillingAccount>), Problem> {
    Ok((
        StatusCode::CREATED,
        Json(store::create_account(&s.pool, s.today(), &s.issuer, n).await?),
    ))
}

pub async fn get_account(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Json<BillingAccount>, Problem> {
    Ok(Json(store::account(&s.pool, id).await?))
}

/// The customer moves: a dated change; bills sealed before keep the old address.
pub async fn address(
    State(s): State<AppState>,
    Id(id): Id,
    Body(n): Body<store::NewAddress>,
) -> Result<Json<Customer>, Problem> {
    Ok(Json(store::move_customer(&s.pool, s.today(), id, n).await?))
}

/// The account pays differently from a date, validated as at creation.
pub async fn payment(
    State(s): State<AppState>,
    Id(id): Id,
    Body(c): Body<store::PaymentChange>,
) -> Result<Json<BillingAccount>, Problem> {
    Ok(Json(
        store::change_payment(&s.pool, s.today(), &s.issuer, id, c).await?,
    ))
}

/// Sets or removes where the account's invoices go.
pub async fn invoice_email(
    State(s): State<AppState>,
    Id(id): Id,
    Body(e): Body<store::InvoiceEmail>,
) -> Result<Json<BillingAccount>, Problem> {
    Ok(Json(
        store::change_invoice_email(&s.pool, s.today(), id, e).await?,
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    q: String,
    after: Option<Uuid>,
}

/// Customers by name or customer number: at least two characters, at most 20.
pub async fn search(
    State(s): State<AppState>,
    crate::api::Params(q): crate::api::Params<SearchQuery>,
) -> Result<Json<telco_service::page::Page<store::Found>>, Problem> {
    Ok(Json(store::search(&s.pool, &q.q, q.after).await?))
}

/// The contracts an account pays.
pub async fn account_contracts(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<store::ContractView>>, Problem> {
    Ok(Json(
        store::account_contracts(&s.pool, id, s.lead_days, s.today()).await?,
    ))
}
