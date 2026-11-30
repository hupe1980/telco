use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use telco_core::contract::{Termination, TransparencyBlock};
use telco_core::period::{date_str, opt_date_str};
use time::Date;

use super::{AppState, Body, Id, Params};
use crate::problem::Problem;
use crate::store::{self, Approval, Contract, ContractView, NewContract, NewTermination};

pub async fn create(
    State(s): State<AppState>,
    Body(n): Body<NewContract>,
) -> Result<(StatusCode, Json<ContractView>), Problem> {
    let c: Contract = store::create_contract(&s.pool, s.today(), n).await?;
    Ok((
        StatusCode::CREATED,
        Json(store::contract_view(&s.pool, c.id, s.lead_days, s.today()).await?),
    ))
}

pub async fn get(State(s): State<AppState>, Id(id): Id) -> Result<Json<ContractView>, Problem> {
    Ok(Json(
        store::contract_view(&s.pool, id, s.lead_days, s.today()).await?,
    ))
}

pub async fn approve(
    State(s): State<AppState>,
    Id(id): Id,
    Body(a): Body<Approval>,
) -> Result<Json<ContractView>, Problem> {
    store::approve(&s.pool, s.today(), id, a).await?;
    Ok(Json(
        store::contract_view(&s.pool, id, s.lead_days, s.today()).await?,
    ))
}

pub async fn void(State(s): State<AppState>, Id(id): Id) -> Result<Json<ContractView>, Problem> {
    store::void(&s.pool, s.today(), id).await?;
    Ok(Json(
        store::contract_view(&s.pool, id, s.lead_days, s.today()).await?,
    ))
}

pub async fn terminate(
    State(s): State<AppState>,
    Id(id): Id,
    Body(n): Body<NewTermination>,
) -> Result<Json<Termination>, Problem> {
    Ok(Json(store::terminate(&s.pool, s.today(), id, n).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewQuery {
    #[serde(with = "date_str")]
    received_on: Date,
    #[serde(default, with = "opt_date_str")]
    requested_on: Option<Date>,
}

pub async fn preview(
    State(s): State<AppState>,
    Id(id): Id,
    Params(q): Params<PreviewQuery>,
) -> Result<Json<Termination>, Problem> {
    let n = NewTermination {
        received_on: q.received_on,
        requested_on: q.requested_on,
    };
    Ok(Json(store::preview_termination(&s.pool, id, &n).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnQuery {
    #[serde(default, with = "opt_date_str")]
    on: Option<Date>,
}

pub async fn transparency(
    State(s): State<AppState>,
    Id(id): Id,
    Params(q): Params<OnQuery>,
) -> Result<Json<TransparencyBlock>, Problem> {
    Ok(Json(
        store::transparency(&s.pool, id, q.on.unwrap_or_else(|| s.today())).await?,
    ))
}
