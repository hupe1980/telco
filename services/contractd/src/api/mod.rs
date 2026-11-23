//! contractd's HTTP surface: everything behind the token except `/health`,
//! `/openapi.yaml` and `/event-types`; strict JSON bodies, RFC 9457 problems, the test
//! clock routed only when one is configured, `/mcp` only when switched on.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router, middleware};
use sqlx::PgPool;
use telco_service::auth::{Caller, Keys, require_key};
use telco_service::clock::Clock;
pub use telco_service::extract::{BODY_LIMIT, Body, Id, PAGE_LIMIT, Params};
use telco_service::feed::{self, FeedQuery};
use telco_service::problem::Problem;
use telco_service::webhooks::{self, Hub};

mod clock;
mod contracts;
mod customers;
mod letters;
mod signups;
mod subscriptions;

/// The `source` of contractd's events.
pub const SOURCE: &str = telco_events::sources::CONTRACTD;

/// Shared state.
#[derive(Clone)]
pub struct AppState {
    /// The runtime pool.
    pub pool: PgPool,
    /// The clock.
    pub clock: Arc<dyn Clock>,
    /// Renewal-notice lead time in days.
    pub lead_days: u16,
    /// The operator every letter names.
    pub issuer: Arc<telco::document::Issuer>,
    /// Where the events go: configured subscribers and webhooks.
    pub hub: Arc<Hub>,
}

impl AppState {
    /// The clock's today.
    pub fn today(&self) -> time::Date {
        self.clock.today()
    }
}

/// Every route contractd serves, as `(method, path)`. The router, the `OpenAPI` document
/// and the auth test are all checked against this one table.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("GET", "/openapi.yaml"),
    ("GET", "/event-types"),
    ("POST", "/signups"),
    ("POST", "/customers"),
    ("GET", "/customers"),
    ("GET", "/customers/{id}"),
    ("POST", "/customers/{id}/address"),
    ("POST", "/billing-accounts"),
    ("GET", "/billing-accounts/{id}"),
    ("GET", "/billing-accounts/{id}/contracts"),
    ("POST", "/billing-accounts/{id}/payment"),
    ("POST", "/billing-accounts/{id}/invoice-email"),
    ("POST", "/contracts"),
    ("GET", "/contracts/{id}"),
    ("POST", "/contracts/{id}/approval"),
    ("POST", "/contracts/{id}/void"),
    ("POST", "/contracts/{id}/termination"),
    ("GET", "/contracts/{id}/termination-preview"),
    ("GET", "/contracts/{id}/transparency"),
    ("GET", "/contracts/{id}/renewal-notice/html"),
    ("GET", "/contracts/{id}/renewal-notice/pdf"),
    ("POST", "/contracts/{id}/subscriptions"),
    ("GET", "/subscriptions/{id}"),
    ("POST", "/subscriptions/{id}/activation"),
    ("POST", "/subscriptions/{id}/restriction"),
    ("POST", "/subscriptions/{id}/restriction-lift"),
    ("POST", "/subscriptions/{id}/plan-change"),
    ("POST", "/subscriptions/{id}/identifiers"),
    ("GET", "/events"),
    ("POST", "/webhooks"),
    ("GET", "/webhooks"),
    ("GET", "/webhooks/{name}"),
    ("DELETE", "/webhooks/{name}"),
    ("POST", "/webhooks/{name}/test"),
    ("GET", "/webhooks/{name}/deliveries"),
    ("POST", "/webhooks/{name}/replay"),
    ("GET", "/clock"),
    ("PUT", "/clock"),
];

/// Routes answered without a token.
pub const OPEN: &[&str] = &[
    "/health",
    "/health/live",
    "/health/ready",
    "/openapi.yaml",
    "/event-types",
];

/// The `OpenAPI` 3.1 description of [`ROUTES`].
pub const OPENAPI: &str = include_str!("../../openapi.yaml");

/// What contractd consumes (nothing yet; M7 adds `de.esales.montage.*`).
pub const CONSUMES: &[&str] = &[];

/// The router. `mcp` is the `/mcp` service, mounted inside the token layer when given.
pub fn router(state: AppState, keys: Keys, mcp: Option<Router>) -> Router {
    let mut protected = Router::new()
        .route("/signups", post(signups::create))
        .route("/customers", post(customers::create).get(customers::search))
        .route("/customers/{id}", get(customers::get))
        .route("/customers/{id}/address", post(customers::address))
        .route("/billing-accounts", post(customers::create_account))
        .route("/billing-accounts/{id}", get(customers::get_account))
        .route("/billing-accounts/{id}/payment", post(customers::payment))
        .route(
            "/billing-accounts/{id}/contracts",
            get(customers::account_contracts),
        )
        .route(
            "/billing-accounts/{id}/invoice-email",
            post(customers::invoice_email),
        )
        .route("/contracts", post(contracts::create))
        .route("/contracts/{id}", get(contracts::get))
        .route("/contracts/{id}/approval", post(contracts::approve))
        .route("/contracts/{id}/void", post(contracts::void))
        .route("/contracts/{id}/termination", post(contracts::terminate))
        .route(
            "/contracts/{id}/termination-preview",
            get(contracts::preview),
        )
        .route("/contracts/{id}/transparency", get(contracts::transparency))
        .route(
            "/contracts/{id}/renewal-notice/html",
            get(letters::renewal_notice_html),
        )
        .route(
            "/contracts/{id}/renewal-notice/pdf",
            get(letters::renewal_notice_pdf),
        )
        .route("/contracts/{id}/subscriptions", post(subscriptions::create))
        .route("/subscriptions/{id}", get(subscriptions::get))
        .route(
            "/subscriptions/{id}/activation",
            post(subscriptions::activate),
        )
        .route(
            "/subscriptions/{id}/restriction",
            post(subscriptions::restrict),
        )
        .route(
            "/subscriptions/{id}/restriction-lift",
            post(subscriptions::lift),
        )
        .route(
            "/subscriptions/{id}/plan-change",
            post(subscriptions::change_plan),
        )
        .route(
            "/subscriptions/{id}/identifiers",
            post(subscriptions::identifier),
        )
        .route("/events", get(events));
    if state.clock.is_test() {
        protected = protected.route("/clock", get(clock::get).put(clock::set));
    }
    let mut protected = protected
        .with_state(state.clone())
        .merge(webhooks::routes(state.pool.clone(), state.hub.clone()));
    if let Some(mcp) = mcp {
        protected = protected.merge(mcp);
    }
    // After routing, so the role table sees the route template.
    // Layers run outside in: the key first (it names the caller), then idempotency.
    let protected = protected
        .route_layer(middleware::from_fn_with_state(
            state.pool.clone(),
            telco_service::idempotency::remember,
        ))
        .route_layer(middleware::from_fn_with_state(keys, require_key));
    Router::new()
        .route("/health", get(health))
        .route("/health/live", get(telco_service::health::live))
        .route(
            "/health/ready",
            get(|State(s): State<AppState>| async move { telco_service::health::ready(&s.pool).await }),
        )
        .route("/openapi.yaml", get(openapi))
        .route("/event-types", get(event_types))
        .with_state(state)
        .merge(protected)
        .fallback(|| async { Problem::not_found("route") })
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

async fn events(
    State(s): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Params(q): Params<FeedQuery>,
) -> Result<Json<feed::Feed>, Problem> {
    Ok(Json(feed::page(&s.pool, SOURCE, &q, &caller).await?))
}

async fn openapi() -> impl IntoResponse {
    ([(CONTENT_TYPE, "application/yaml")], OPENAPI)
}

async fn event_types() -> Json<serde_json::Value> {
    Json(feed::catalogue(SOURCE, CONSUMES))
}

async fn health(State(s): State<AppState>) -> Json<serde_json::Value> {
    let db = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&s.pool)
        .await
        .is_ok();
    let backlog = telco_service::delivery::backlog(&s.pool)
        .await
        .unwrap_or_default();
    let behind = backlog.iter().any(|b| b.pending > 0 || b.paused);
    Json(serde_json::json!({
        "service": "contractd",
        "status": if !db { "degraded" } else if behind { "behind" } else { "ok" },
        "database": if db { "ok" } else { "unavailable" },
        "clock": if s.clock.is_test() { "test" } else { "system" },
        "subscribers": backlog,
    }))
}
