use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use telco::contract::Transition;

use super::{AppState, Body, Id};
use crate::problem::Problem;
use crate::store::{self, NewIdentifier, NewSubscription, OnDate, PlanChange, SubscriptionView};

pub async fn create(
    State(s): State<AppState>,
    Id(contract): Id,
    Body(n): Body<NewSubscription>,
) -> Result<(StatusCode, Json<SubscriptionView>), Problem> {
    Ok((
        StatusCode::CREATED,
        Json(store::create_subscription(&s.pool, s.today(), contract, n).await?),
    ))
}

pub async fn get(State(s): State<AppState>, Id(id): Id) -> Result<Json<SubscriptionView>, Problem> {
    Ok(Json(store::subscription_view(&s.pool, id).await?))
}

pub async fn activate(
    State(s): State<AppState>,
    Id(id): Id,
    Body(d): Body<OnDate>,
) -> Result<Json<SubscriptionView>, Problem> {
    Ok(Json(
        store::step(&s.pool, s.today(), id, Transition::Activate, d.on).await?,
    ))
}

pub async fn restrict(
    State(s): State<AppState>,
    Id(id): Id,
    Body(d): Body<OnDate>,
) -> Result<Json<SubscriptionView>, Problem> {
    Ok(Json(
        store::step(&s.pool, s.today(), id, Transition::Restrict, d.on).await?,
    ))
}

pub async fn lift(
    State(s): State<AppState>,
    Id(id): Id,
    Body(d): Body<OnDate>,
) -> Result<Json<SubscriptionView>, Problem> {
    Ok(Json(
        store::step(&s.pool, s.today(), id, Transition::Lift, d.on).await?,
    ))
}

pub async fn change_plan(
    State(s): State<AppState>,
    Id(id): Id,
    Body(p): Body<PlanChange>,
) -> Result<Json<SubscriptionView>, Problem> {
    Ok(Json(store::change_plan(&s.pool, s.today(), id, p).await?))
}

pub async fn identifier(
    State(s): State<AppState>,
    Id(id): Id,
    Body(n): Body<NewIdentifier>,
) -> Result<Json<SubscriptionView>, Problem> {
    Ok(Json(
        store::assign_identifier(&s.pool, s.today(), id, n).await?,
    ))
}
