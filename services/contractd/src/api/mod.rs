//! contractd's HTTP surface: everything behind the token except `/openapi.yaml`,
//! `/event-types` and the signed `/inbox`; strict JSON bodies, RFC 9457 problems, the test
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

mod appointments;
mod cancellation;
mod carrier;
mod clock;
mod contracts;
mod customers;
mod erasure;
mod letters;
mod outages;
mod selfcare;
mod signups;
mod subscriptions;

/// The catalogue `source` of contractd's events; under `TELCO_SOURCE` they carry
/// [`Hub::source`] instead.
pub const SOURCE: &str = telco_events::sources::CONTRACTD;

/// Shared state.
#[derive(Clone)]
pub struct AppState {
    /// Private finance readback.
    pub accounting: Option<crate::config::AccountingPeer>,
    /// Who may deliver to `POST /inbox`.
    pub inbox: Arc<Vec<crate::config::InboxSender>>,
    /// The runtime pool.
    pub pool: PgPool,
    /// The clock.
    pub clock: Arc<dyn Clock>,
    /// Renewal-notice lead time in days.
    pub lead_days: u16,
    /// The operator every letter names.
    pub issuer: Arc<telco_core::document::Issuer>,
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
    ("GET", "/kuendigen"),
    ("GET", "/kuendigen/bestaetigen"),
    ("POST", "/kuendigen"),
    ("GET", "/selfcare/service"),
    ("GET", "/selfcare/block-requests"),
    ("GET", "/selfcare/cancellations"),
    ("POST", "/selfcare/cancellations/{id}/decision"),
    ("PUT", "/selfcare/subscriptions/{id}/facts/{request}"),
    ("PUT", "/selfcare/subscriptions/{id}/blocks/{request}"),
    ("PUT", "/selfcare/mailbox/{id}/read"),
    ("POST", "/agent-plan-changes"),
    ("GET", "/status"),
    ("GET", "/openapi.yaml"),
    ("GET", "/event-types"),
    ("GET", "/outage-cases"),
    ("GET", "/outage-claims/{request}"),
    ("GET", "/outage-cases/{case}"),
    ("GET", "/outage-cases/{case}/award"),
    ("PUT", "/outage-cases/{case}/claims/{request}"),
    ("PUT", "/outage-cases/{case}/reviews/{revision}"),
    ("POST", "/outage-cases/{case}/approval"),
    ("GET", "/selfcare/subscriptions/{id}/outages/{case}"),
    (
        "GET",
        "/selfcare/subscriptions/{id}/outages/{case}/claims/{request}",
    ),
    (
        "PUT",
        "/selfcare/subscriptions/{id}/outages/{case}/claims/{request}",
    ),
    ("GET", "/appointment-cases"),
    ("POST", "/appointment-cases"),
    ("GET", "/appointment-cases/{id}"),
    ("GET", "/appointment-cases/{id}/award"),
    ("POST", "/appointment-cases/{id}/evidence"),
    ("POST", "/appointment-cases/{id}/decision"),
    ("POST", "/appointment-cases/{id}/approval"),
    ("GET", "/carrier-orders"),
    ("POST", "/carrier-orders"),
    ("POST", "/carrier-messages"),
    ("POST", "/signups"),
    ("POST", "/customers"),
    ("GET", "/customers"),
    ("GET", "/customers/{id}"),
    ("POST", "/customers/{id}/address"),
    ("POST", "/customers/{id}/erasure"),
    ("POST", "/inbox"),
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

/// Routes answered without a token (`/inbox` checks its signature instead).
pub const OPEN: &[&str] = &[
    "/inbox",
    "/kuendigen",
    "/kuendigen/bestaetigen",
    "/openapi.yaml",
    "/event-types",
];

/// The `OpenAPI` 3.1 description of [`ROUTES`].
pub const OPENAPI: &str = include_str!("../../openapi.yaml");

/// Shared profiles contractd takes, under any event type, routed by their `dataschema`.
pub const CONSUMES: &[feed::Profile] = &[
    feed::Profile {
        name: "appointment@1",
        dataschema: appointments::PROFILE,
        meaning: "A field visit was agreed (confirmed), done (completed), failed or called off (cancelled): evidence for the § 58 Abs. 4 TKG case it names in client_reference. Members the profile gained later are ignored.",
        route: "POST /appointment-cases/{id}/evidence",
    },
    feed::Profile {
        name: "erasure@1",
        dataschema: telco_service::roles::ERASURE,
        meaning: "Another role erased a person: the customers whose hand-over that sender made are erased, and the answer is a de.telco.erasure.confirmed (erased, retained, pending until the last contract ends, or none-held).",
        route: "POST /inbox",
    },
];

fn appointment_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/appointment-cases",
            get(appointments::list).post(appointments::register),
        )
        .route("/appointment-cases/{id}", get(appointments::get))
        .route("/appointment-cases/{id}/award", get(appointments::award))
        .route(
            "/appointment-cases/{id}/evidence",
            post(appointments::evidence),
        )
        .route(
            "/appointment-cases/{id}/decision",
            post(appointments::decide),
        )
        .route(
            "/appointment-cases/{id}/approval",
            post(appointments::approve),
        )
}

/// The router. `mcp` is the `/mcp` service, mounted inside the token layer when given.
pub fn router(state: AppState, keys: Keys, mcp: Option<Router>) -> Router {
    let mut protected = appointment_routes()
        .merge(outages::routes())
        .merge(selfcare::routes())
        .merge(cancellation::review_routes())
        .route("/agent-plan-changes", post(subscriptions::agent_change))
        .route(
            "/carrier-orders",
            get(carrier::list).post(carrier::register),
        )
        .route("/carrier-messages", post(carrier::receive))
        .route("/signups", post(signups::create))
        .route("/customers", post(customers::create).get(customers::search))
        .route("/customers/{id}", get(customers::get))
        .route("/customers/{id}/address", post(customers::address))
        .route("/customers/{id}/erasure", post(erasure::erase))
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
        .route("/events", get(events))
        .route("/status", get(status));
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
        .route_layer(middleware::from_fn_with_state(keys, require_key))
        .layer(middleware::map_response(selfcare::private_response));
    let router = Router::new()
        .merge(cancellation::public_routes())
        .route("/openapi.yaml", get(openapi))
        .route("/event-types", get(event_types))
        .route("/inbox", post(erasure::receive))
        .with_state(state)
        .merge(protected)
        .fallback(|| async { Problem::not_found("route") })
        .layer(DefaultBodyLimit::max(BODY_LIMIT));
    telco_service::ops::instrument(router, "contractd")
}

async fn events(
    State(s): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Params(q): Params<FeedQuery>,
) -> Result<Json<feed::Feed>, Problem> {
    Ok(Json(feed::page(&s.pool, &s.hub.source, &q, &caller).await?))
}

async fn openapi() -> impl IntoResponse {
    ([(CONTENT_TYPE, "application/yaml")], OPENAPI)
}

async fn event_types(State(s): State<AppState>) -> Json<serde_json::Value> {
    Json(feed::catalogue(
        &s.hub,
        telco_service::roles::EMITTED,
        &[],
        CONSUMES,
    ))
}

/// `GET /status`: today, the clock and each subscriber's delivery backlog, for the Desk.
async fn status(State(s): State<AppState>) -> Json<serde_json::Value> {
    let db = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&s.pool)
        .await
        .is_ok();
    let backlog = telco_service::delivery::backlog(&s.pool).await;
    let degraded = !db || backlog.is_err();
    let backlog = backlog.unwrap_or_default();
    let behind = backlog.iter().any(|b| b.pending > 0 || b.paused);
    Json(serde_json::json!({
        "service": "contractd",
        "today": telco_core::period::iso(s.today()),
        "status": if degraded { "degraded" } else if behind { "behind" } else { "ok" },
        "database": if db { "ok" } else { "unavailable" },
        "clock": if s.clock.is_test() { "test" } else { "system" },
        "subscribers": backlog,
    }))
}
