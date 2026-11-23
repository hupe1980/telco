//! billd's HTTP surface: everything behind the token except `/health`,
//! `/openapi.yaml`, `/event-types` and `/inbox` (authenticated by its signature);
//! strict JSON bodies, RFC 9457 problems, the test clock routed only when one is
//! configured, `/mcp` only when switched on.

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
use telco_service::webhook::Secret;

use crate::source::Source;

mod billing;
mod clock;
mod documents;
mod inbox;

/// The `source` of billd's events.
pub const SOURCE: &str = telco_events::sources::BILLD;

/// Shared state.
#[derive(Clone)]
pub struct AppState {
    /// The runtime pool.
    pub pool: PgPool,
    /// The clock.
    pub clock: Arc<dyn Clock>,
    /// The loaded price books.
    pub books: Arc<crate::books::Registry>,
    /// The ledger; `None` only where a test does not need one.
    pub ledger: Option<Arc<crate::ledger::Handle>>,
    /// The operator every bill names.
    pub issuer: Arc<telco::document::Issuer>,
    /// Where contract facts are read from.
    pub source: Arc<Source>,
    /// The secrets an inbox delivery may be signed with.
    pub inbox_secrets: Arc<Vec<Secret>>,
    /// Where billd's events go: webhooks (billd has no configured subscriber).
    pub hub: Arc<telco_service::webhooks::Hub>,
}

impl AppState {
    /// The clock's today.
    pub fn today(&self) -> time::Date {
        self.clock.today()
    }
}

/// Every route billd serves, as `(method, path)`. The router, the `OpenAPI` document and
/// the auth test are all checked against this one table.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("GET", "/openapi.yaml"),
    ("GET", "/event-types"),
    ("POST", "/inbox"),
    ("POST", "/usage"),
    ("GET", "/billing-accounts/{id}/open-bill"),
    ("GET", "/billing-accounts/{id}/open-bill/html"),
    ("GET", "/billing-accounts/{id}/bills"),
    ("GET", "/billing-accounts/{id}/holds"),
    ("GET", "/billing-accounts/{id}/balance"),
    ("GET", "/bills/{id}"),
    ("POST", "/bills/{id}/credit-note"),
    ("GET", "/bills/{id}/html"),
    ("GET", "/bills/{id}/pdf"),
    ("GET", "/bills/{id}/xml"),
    ("GET", "/price-books"),
    ("GET", "/price-books/diff"),
    ("GET", "/price-books/{ref}"),
    ("GET", "/quote"),
    ("GET", "/holds"),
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

/// Routes answered without a bearer token (`/inbox` checks its signature instead).
pub const OPEN: &[&str] = &[
    "/health",
    "/health/live",
    "/health/ready",
    "/openapi.yaml",
    "/event-types",
    "/inbox",
];

/// The `OpenAPI` 3.1 description of [`ROUTES`].
pub const OPENAPI: &str = include_str!("../../openapi.yaml");

/// The contract facts billd consumes.
pub const CONSUMES: &[&str] = &[
    "de.telco.customer.*",
    "de.telco.billing-account.*",
    "de.telco.contract.*",
    "de.telco.subscription.*",
];

/// The router. `mcp` is the `/mcp` service, mounted inside the token layer when given.
pub fn router(state: AppState, keys: Keys, mcp: Option<Router>) -> Router {
    let mut protected = Router::new()
        .route("/usage", post(billing::usage))
        .route("/billing-accounts/{id}/open-bill", get(billing::open_bill))
        .route(
            "/billing-accounts/{id}/open-bill/html",
            get(documents::open_bill_html),
        )
        .route("/billing-accounts/{id}/bills", get(billing::bills))
        .route("/billing-accounts/{id}/holds", get(billing::holds))
        .route("/billing-accounts/{id}/balance", get(billing::balance))
        .route("/bills/{id}", get(billing::bill))
        .route("/bills/{id}/credit-note", post(billing::credit_note))
        .route("/bills/{id}/html", get(documents::bill_html))
        .route("/bills/{id}/pdf", get(documents::bill_pdf))
        .route("/bills/{id}/xml", get(documents::bill_xml))
        .route("/price-books", get(billing::price_books))
        .route("/price-books/diff", get(billing::price_book_diff))
        .route("/price-books/{ref}", get(billing::price_book))
        .route("/quote", get(billing::quote))
        .route("/holds", get(billing::open_holds))
        .route("/events", get(events));
    if state.clock.is_test() {
        protected = protected.route("/clock", get(clock::get).put(clock::set));
    }
    let mut protected = protected
        .with_state(state.clone())
        .merge(telco_service::webhooks::routes(
            state.pool.clone(),
            state.hub.clone(),
        ));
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
        .route("/inbox", post(inbox::receive))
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
    Json(serde_json::json!({
        "service": "billd",
        "status": if db { "ok" } else { "degraded" },
        "database": if db { "ok" } else { "unavailable" },
        "clock": if s.clock.is_test() { "test" } else { "system" },
        "books": s.books.list().len(),
        "ledger": s.ledger.is_some(),
    }))
}
