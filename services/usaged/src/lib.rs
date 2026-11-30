//! Fixed-line mediation. The usage owner classifies and conserves switch records;
//! the billing owner accepts classified facts and determines their financial result.
mod classify;
pub mod evn;
mod intake;
use axum::{
    Extension, Json, Router, extract::State, http::header, middleware, response::Response,
    routing::get,
};
pub use classify::Plan;
pub use intake::retry_one;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use telco_service::{
    auth::{Keys, require_key},
    clock::Clock,
    db::Schema,
    extract::Body,
    problem::Problem,
};
use time::Date;

pub const SCHEMA: Schema = Schema {
    name: "usaged",
    sql: &[
        include_str!("../migrations/schema.sql"),
        include_str!("../migrations/evn.sql"),
    ],
    history: &["voice_batches", "voice_receipts"],
};
pub const OPENAPI: &str = include_str!("../openapi.yaml");
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("GET", "/openapi.yaml"),
    ("GET", "/clock"),
    ("PUT", "/clock"),
    ("GET", "/usage/events"),
    ("GET", "/voice-batches"),
    ("GET", "/voice-batches/{id}"),
    ("PUT", "/voice-batches/{id}"),
    ("PUT", "/evn/preferences/{id}"),
    ("GET", "/evn/bills/{id}"),
    ("POST", "/evn/purge"),
];
#[derive(Clone)]
pub struct App {
    pub pool: sqlx::PgPool,
    pub clock: Arc<dyn Clock>,
    pub client: reqwest::Client,
    pub billd_url: String,
    pub token: String,
    pub plan: Arc<Plan>,
    pub protected: Option<Arc<evn::Protection>>,
}
impl App {
    pub fn today(&self) -> Date {
        self.clock.today()
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClockCmd {
    #[serde(with = "telco_core::period::date_str")]
    today: Date,
}
async fn clock(State(s): State<App>) -> Json<Value> {
    Json(json!({"kind":"test","today":s.today().to_string()}))
}
async fn set_clock(State(s): State<App>, Body(b): Body<ClockCmd>) -> Result<Json<Value>, Problem> {
    s.clock.set(b.today);
    evn::run_purge(&s).await?;
    Ok(clock(State(s)).await)
}
async fn events(
    State(s): State<App>,
    Extension(c): Extension<telco_service::auth::Caller>,
    telco_service::extract::Params(q): telco_service::extract::Params<
        telco_service::feed::FeedQuery,
    >,
) -> Result<Json<telco_service::feed::Feed>, Problem> {
    Ok(Json(
        telco_service::feed::page(&s.pool, telco_events::sources::USAGED, &q, &c).await?,
    ))
}
pub fn router(s: App, keys: Keys) -> Router {
    let mut r = evn::router()
        .route("/usage/events", get(events))
        .route("/voice-batches", get(intake::list))
        .route(
            "/voice-batches/{id}",
            get(intake::receipt).put(intake::import),
        );
    if s.clock.is_test() {
        r = r.route("/clock", get(clock).put(set_clock));
    }
    r.route_layer(middleware::from_fn_with_state(keys, require_key))
        .layer(middleware::map_response(|mut res: Response| async move {
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("private, no-store"),
            );
            res.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                header::HeaderValue::from_static("nosniff"),
            );
            res
        }))
        .route(
            "/health",
            get(|| async { Json(json!({"status":"ok","service":"usaged"})) }),
        )
        .route("/health/live", get(telco_service::health::live))
        .route(
            "/health/ready",
            get(|State(s): State<App>| async move { telco_service::health::ready(&s.pool).await }),
        )
        .route(
            "/openapi.yaml",
            get(|| async { ([(header::CONTENT_TYPE, "application/yaml")], OPENAPI) }),
        )
        .fallback(|| async { Problem::not_found("Ressource") })
        .method_not_allowed_fallback(|| async {
            Problem::new(
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                "method-not-allowed",
                "Diese Methode ist hier nicht verfügbar.",
            )
        })
        .with_state(s)
}
