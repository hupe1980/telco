//! Authenticated billing, operator and agent APIs. Health, API descriptions and
//! public tariff checks are anonymous. Inbox deliveries carry a signature.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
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
mod dispatch_review;
mod documents;
mod finance_close;
pub(crate) use documents::bill_pdf;
mod inbox;
pub(crate) mod meter;
mod mobile;
mod product_usage;
mod tmf;
mod usage_history;
mod voice;
pub(crate) mod voice_facts;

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
    pub issuer: Arc<telco_core::document::Issuer>,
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
    ("GET", "/selfcare/billing"),
    ("GET", "/selfcare/bills/{id}"),
    ("GET", "/selfcare/bills/{id}/original"),
    ("PUT", "/selfcare/bills/{id}/objections/{case_id}"),
    ("PUT", "/selfcare/mailbox/{id}/read"),
    ("GET", "/selfcare/preview"),
    ("POST", "/selfcare/bills/{id}/verification"),
    ("DELETE", "/selfcare/bills/{id}/verification"),
    ("GET", "/billing-objections"),
    ("PUT", "/billing-objections/{id}/decision"),
    ("PUT", "/billing-objections/{id}/resolution"),
    ("GET", "/nachrechnen/{token}"),
    ("GET", "/nachrechnen/{token}/bundle"),
    ("GET", "/nachrechnen/{token}/qr.svg"),
    ("GET", "/nachrechnen/verify.js"),
    ("POST", "/billing-accounts/{id}/agent-evidence"),
    ("POST", "/billing-accounts/{id}/agent-answers"),
    ("GET", "/billing-accounts/{id}/agent-answers/{answer}"),
    ("PUT", "/agent/contacts/{id}"),
    ("PUT", "/agent/contacts/{id}/outcome"),
    ("GET", "/agent/contact-metrics"),
    ("POST", "/agent/mcp"),
    ("POST", "/agent/proposals"),
    ("GET", "/agent/proposals"),
    ("GET", "/agent/proposals/{id}"),
    ("PUT", "/agent/proposals/{id}/decision"),
    ("GET", "/agent/dispatches"),
    ("PUT", "/agent/dispatches/{id}/ack"),
    ("GET", "/health"),
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("GET", "/openapi.yaml"),
    ("GET", "/event-types"),
    ("POST", "/inbox"),
    ("POST", "/mcp/public"),
    ("GET", product_usage::COLLECTION),
    ("GET", product_usage::ITEM),
    ("GET", "/mobile-holds"),
    ("GET", "/mobile-measurements/{id}"),
    ("PUT", "/mobile-holds/{id}/disposition"),
    ("POST", "/mobile-holds/{id}/retry"),
    ("PUT", "/mobile-batches/{id}"),
    ("PUT", "/mobile-mappings/{id}"),
    ("GET", "/subscriptions/{id}/mobile-meter"),
    ("GET", "/subscriptions/{id}/mobile-meter/html"),
    ("PUT", "/subscriptions/{id}/mobile-meter/preference"),
    ("PUT", "/subscriptions/{id}/mobile-meter/coverage"),
    ("GET", "/mobile-warnings"),
    ("PUT", "/mobile-warnings/{id}/delivery"),
    ("POST", "/mobile/roaming-controls"),
    ("POST", "/mobile/roaming-assessments"),
    ("GET", tmf::COLLECTION),
    ("GET", tmf::ITEM),
    ("POST", "/online-charging/entitlements"),
    ("PUT", "/online-charging/reports/{id}"),
    ("GET", "/online-charging/reconciliation"),
    ("POST", "/prepaid/enrollments"),
    ("GET", "/prepaid/ratings/{id}"),
    ("GET", "/prepaid/rating-metrics"),
    ("GET", "/finance-close/{period}"),
    ("POST", "/usage"),
    ("GET", "/subscriptions/{id}/usage"),
    ("PUT", "/classified-voice-batches/{id}"),
    ("GET", "/voice-invoice-facts/{id}"),
    ("POST", "/voice-invoice-facts/lookup"),
    ("POST", "/voice-invoice-facts/purge"),
    ("GET", "/invoice-dispatches"),
    ("PUT", "/invoice-dispatches/{id}"),
    ("GET", "/billing-accounts/{id}/open-bill"),
    ("GET", "/billing-accounts/{id}/open-bill/html"),
    ("GET", "/billing-accounts/{id}/bills"),
    ("GET", "/billing-accounts/{id}/holds"),
    ("GET", "/billing-accounts/{id}/balance"),
    ("GET", "/bills/{id}"),
    ("GET", "/bills/{id}/investigation-evidence"),
    ("GET", "/bill-replays/{reference}"),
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
    "/mcp/public",
    "/nachrechnen/{token}",
    "/nachrechnen/{token}/bundle",
    "/nachrechnen/{token}/qr.svg",
    "/nachrechnen/verify.js",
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

fn mobile_routes() -> Router<AppState> {
    Router::new()
        .merge(crate::proposals::routes())
        .route("/agent/contacts/{id}", put(crate::contacts::open))
        .route(
            "/agent/contacts/{id}/outcome",
            put(crate::contacts::outcome),
        )
        .route("/agent/contact-metrics", get(crate::contacts::metrics))
        .route(product_usage::COLLECTION, get(product_usage::list))
        .route(product_usage::ITEM, get(product_usage::get))
        .route("/mobile-holds", get(mobile::holds))
        .route("/mobile-measurements/{id}", get(product_usage::evidence))
        .route("/mobile-holds/{id}/disposition", put(mobile::exclude))
        .route("/mobile-holds/{id}/retry", post(mobile::retry))
        .route("/mobile-batches/{id}", put(mobile::import))
        .route("/mobile-mappings/{id}", put(mobile::mapping))
        .route("/subscriptions/{id}/mobile-meter", get(meter::view))
        .route("/subscriptions/{id}/mobile-meter/html", get(meter::html))
        .route(
            "/subscriptions/{id}/mobile-meter/preference",
            put(meter::preference),
        )
        .route(
            "/subscriptions/{id}/mobile-meter/coverage",
            put(meter::coverage),
        )
        .route("/mobile-warnings", get(meter::warnings))
        .route("/mobile-warnings/{id}/delivery", put(meter::delivery))
        .route(
            "/mobile/roaming-controls",
            post(crate::mobile_policy::provision),
        )
        .route(
            "/mobile/roaming-assessments",
            post(crate::mobile_policy::assess),
        )
}

/// The router. `mcp` is the `/mcp` service, mounted inside the token layer when given.
pub fn router(state: AppState, keys: Keys, mcp: Option<Router>) -> Router {
    let public = crate::public_mcp::router(state.books.published.clone());
    let mut protected = mobile_routes()
        .route(tmf::COLLECTION, get(tmf::list))
        .route(tmf::ITEM, get(tmf::get))
        .route(
            "/classified-voice-batches/{id}",
            put(voice::import).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route("/voice-invoice-facts/{id}", get(voice_facts::invoice))
        .route(
            "/voice-invoice-facts/lookup",
            post(voice_facts::lookup).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route("/voice-invoice-facts/purge", post(voice_facts::purge))
        .route("/invoice-dispatches", get(dispatch_review::snapshot))
        .route("/invoice-dispatches/{id}", put(voice_facts::dispatch))
        .route("/prepaid/enrollments", post(crate::prepaid::enroll))
        .route("/prepaid/ratings/{id}", get(crate::prepaid::evidence))
        .route("/prepaid/rating-metrics", get(crate::prepaid::metrics))
        .route("/finance-close/{period}", get(finance_close::check))
        .route("/usage", post(billing::usage))
        .route("/subscriptions/{id}/usage", get(usage_history::list))
        .route("/billing-accounts/{id}/open-bill", get(billing::open_bill))
        .route(
            "/billing-accounts/{id}/open-bill/html",
            get(documents::open_bill_html),
        )
        .route("/billing-accounts/{id}/bills", get(billing::bills))
        .route("/billing-accounts/{id}/holds", get(billing::holds))
        .route("/billing-accounts/{id}/balance", get(billing::balance))
        .route("/bill-replays/{reference}", get(billing::replay))
        .route("/bills/{id}", get(billing::bill))
        .route(
            "/bills/{id}/investigation-evidence",
            get(billing::investigation),
        )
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
        .merge(crate::selfcare::routes())
        .merge(crate::online::routes())
        .merge(crate::answers::routes())
        .with_state(state.clone())
        .merge(telco_service::webhooks::routes(
            state.pool.clone(),
            state.hub.clone(),
        ));
    if let Some(mcp) = mcp {
        let drafts = state.clone();
        protected = protected.merge(mcp).nest(
            "/agent",
            telco_service::mcp::router(
                move || crate::proposals::mcp::Handler::new(drafts.clone()),
                tokio_util::sync::CancellationToken::new(),
            ),
        );
    } else {
        protected = protected.route("/agent/mcp", post(|| async { Problem::not_found("MCP") }));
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
        .merge(crate::selfcare::public_routes())
        .with_state(state)
        .merge(protected)
        .merge(public)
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
    Json(feed::catalogue(SOURCE, CONSUMES, &[]))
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

pub(crate) fn expired_replay() -> Problem {
    Problem::new(
        axum::http::StatusCode::GONE,
        "bill.replay-expired",
        "Die Aufbewahrungsfrist der zugrunde liegenden Gesprächsdaten ist abgelaufen.",
    )
}
