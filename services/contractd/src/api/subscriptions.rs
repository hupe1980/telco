use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use telco_core::contract::Transition;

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

pub async fn agent_change(
    State(s): State<AppState>,
    Body(cmd): Body<telco_service::remedy::Switch>,
) -> Result<Json<serde_json::Value>, Problem> {
    use serde_json::{Value, json};
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    // Serializes changes to this subscription, including ordinary REST changes.
    let account: uuid::Uuid=sqlx::query_scalar("SELECT c.billing_account_id FROM subscriptions s JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 FOR UPDATE OF s,c")
        .bind(cmd.subscription).fetch_optional(&mut *tx).await?.ok_or_else(||Problem::not_found("Anschluss"))?;
    // Only the freshness observation can differ when a committed command is replayed.
    let mut serialized = json!(cmd);
    serialized
        .as_object_mut()
        .expect("serialized switch")
        .remove("published_book_hash");
    let prior: Option<(Value, Value)> =
        sqlx::query_as("SELECT command,receipt FROM agent_plan_changes WHERE id=$1")
            .bind(cmd.id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((prior, receipt)) = prior {
        if prior == serialized {
            return Ok(Json(receipt));
        }
        return Err(Problem::conflict(
            "agent.command-conflict",
            "Abweichender Auftrag für dieselbe Freigabe.",
        ));
    }
    let current:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('plan',plan,'book',book_version,'from',lower(valid),'to',upper(valid)) FROM plan_assignments p JOIN subscriptions s ON p.subscription_id=s.id JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 AND valid @> $2::date AND c.state='effective' AND (c.termination_effective_on IS NULL OR c.termination_effective_on>$2) AND (s.ends_on IS NULL OR s.ends_on>$2)")
        .bind(cmd.subscription).bind(cmd.from).fetch_optional(&mut *tx).await?;
    if account != cmd.account
        || current.as_ref() != Some(&cmd.current)
        || cmd.from < s.today()
        || cmd.reviewer.trim().is_empty()
        || !cmd
            .reviewed_book_hash
            .strip_prefix("sha256:")
            .is_some_and(|h| h.len() == 64 && h.bytes().all(|ch| ch.is_ascii_hexdigit()))
        || cmd.published_book_hash.as_deref() != Some(cmd.reviewed_book_hash.as_str())
        || cmd.consent_reference.trim().is_empty()
    {
        return Err(Problem::conflict(
            "agent.switch-stale",
            "Tarifstand, Wechseltermin oder Einwilligung ungültig.",
        ));
    }
    let target: telco_core::quote::PlanRef = cmd.plan.parse()?;
    let p = PlanChange {
        book_version: target.book_reference(),
        plan: target.plan,
        from: cmd.from,
    };
    store::change_plan_in(&mut tx, s.today(), cmd.subscription, p).await?;
    let receipt = json!({"id":cmd.id,"subscription":cmd.subscription,"from":cmd.from.to_string(),"plan":cmd.plan});
    sqlx::query("INSERT INTO agent_plan_changes VALUES($1,$2,$3)")
        .bind(cmd.id)
        .bind(serialized)
        .bind(&receipt)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(receipt))
}
