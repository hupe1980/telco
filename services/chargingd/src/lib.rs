//! The prepaid balance, and the grants sessions take from it while they run.
mod engine;
mod rating;
mod views;
mod wallet;
mod wire;
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{StatusCode, header},
    middleware,
    response::Response,
    routing::{get, post, put},
};
pub use rating::load_books;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::BTreeMap, sync::Arc};
use telco_service::{
    auth::{Caller, Keys, require_key},
    clock::Clock,
    db::Schema,
    extract::{Body, Id},
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

pub const SCHEMA: Schema = Schema {
    name: "chargingd",
    sql: &[include_str!("../migrations/schema.sql")],
    history: &["invocations", "prepaid_movements", "prepaid_disputes"],
};
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/openapi.yaml"),
    ("GET", "/clock"),
    ("PUT", "/clock"),
    ("PUT", "/charging-bindings/{id}"),
    ("GET", "/charging-sessions"),
    ("GET", "/charging-sessions/{id}"),
    ("GET", "/charging-metrics"),
    ("POST", "/nchf-convergedcharging/v3/chargingdata"),
    (
        "POST",
        "/nchf-convergedcharging/v3/chargingdata/{id}/update",
    ),
    (
        "POST",
        "/nchf-convergedcharging/v3/chargingdata/{id}/release",
    ),
    ("POST", "/prepaid/wallets"),
    ("GET", "/prepaid/wallets/{id}"),
    ("GET", "/prepaid/wallets/{id}/html"),
    ("GET", "/prepaid/wallets/{id}/agent-evidence"),
    ("PUT", "/prepaid/wallets/{id}/disputes/{case_id}"),
    ("POST", "/prepaid/top-ups"),
    ("POST", "/prepaid/reversals"),
    ("POST", "/prepaid/shortfall-resolutions"),
    ("POST", "/prepaid/charges"),
    ("POST", "/prepaid/caps"),
    ("GET", "/prepaid/settlements"),
    ("PUT", "/prepaid/settlements/{id}"),
    ("GET", "/prepaid/proposals"),
    ("PUT", "/prepaid/proposals/{id}/ack"),
    ("GET", "/prepaid/metrics"),
];
pub const OPENAPI: &str = include_str!("../openapi.yaml");
pub const BASE: &str = "/nchf-convergedcharging/v3/chargingdata";

#[derive(Clone)]
pub struct App {
    pub pool: PgPool,
    pub clock: Arc<dyn Clock>,
    pub books: Arc<BTreeMap<String, telco_core::PriceBook>>,
    pub client: reqwest::Client,
    pub billd_url: String,
    pub token: String,
    /// Transport time, injectable independently of the commercial date.
    pub instant: Arc<dyn Fn() -> i64 + Send + Sync>,
}
impl App {
    /// A service on its own, without peers.
    #[cfg(test)]
    pub(crate) fn for_test(pool: PgPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            books: Arc::default(),
            client: reqwest::Client::new(),
            billd_url: String::new(),
            token: String::new(),
            instant: Arc::new(|| 0),
        }
    }
    pub fn today(&self) -> Date {
        self.clock.today()
    }
    pub fn unix_seconds(&self) -> i64 {
        let seconds = (self.instant)();
        if self.clock.is_test() {
            return test_instant(self.today(), seconds);
        }
        seconds
    }
    async fn remote<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        url: String,
        input: Option<&Value>,
    ) -> Result<T, Problem> {
        let mut req = self.client.request(method, url).bearer_auth(&self.token);
        if let Some(v) = input {
            req = req.json(v);
        }
        let r = req.send().await.map_err(|_| unavailable())?;
        let status = r.status();
        if !status.is_success() {
            if status == StatusCode::NOT_FOUND
                || status == StatusCode::CONFLICT
                || status == StatusCode::UNPROCESSABLE_ENTITY
            {
                return Err(Problem::conflict(
                    "charging.ineligible",
                    "Keine passende Freigabe für diesen Anschluss.",
                ));
            }
            return Err(unavailable());
        }
        r.json().await.map_err(|_| unavailable())
    }
}
fn test_instant(today: Date, seconds: i64) -> i64 {
    let midnight = berlin_midnight(today);
    let day_length = today
        .next_day()
        .map_or(86_400, |next| berlin_midnight(next) - midnight);
    midnight + seconds.rem_euclid(day_length)
}
#[cfg(test)]
mod tests {
    #[test]
    fn injected_time_stays_inside_short_and_long_berlin_days() {
        for (day, hours) in [
            (time::macros::date!(2026 - 03 - 29), 23),
            (time::macros::date!(2026 - 10 - 25), 25),
        ] {
            let start = super::berlin_midnight(day);
            let end = super::berlin_midnight(day.next_day().unwrap());
            assert_eq!(end - start, hours * 3600);
            assert_eq!(super::test_instant(day, hours * 3600 - 1), end - 1);
            assert_eq!(super::test_instant(day, hours * 3600), start);
        }
    }
}
fn berlin_midnight(date: Date) -> i64 {
    jiff::civil::date(
        i16::try_from(date.year()).expect("valid business year"),
        i8::try_from(u8::from(date.month())).expect("month"),
        i8::try_from(date.day()).expect("day"),
    )
    .at(0, 0, 0, 0)
    .in_tz("Europe/Berlin")
    .expect("Berlin midnight")
    .timestamp()
    .as_second()
}
fn invalid() -> Problem {
    Problem::invalid("charging.invalid", "Einheit, Tarif oder Anfrage ungültig.")
}
fn unavailable() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "charging.unavailable",
        "Die Entscheidung ist noch ausstehend. Bitte dieselbe Anfrage wiederholen.",
    )
}
fn missing() -> Problem {
    Problem::not_found("Abrechnungssitzung")
}
#[derive(Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
struct Binding {
    account: Uuid,
    consumer: String,
    subscriber: String,
    rating_group: i64,
    kind: String,
    unit: String,
}
async fn bind(
    State(s): State<App>,
    Id(id): Id,
    Body(b): Body<Binding>,
) -> Result<StatusCode, Problem> {
    if !matches!(b.unit.as_str(), "bytes" | "count")
        || u32::try_from(b.rating_group).is_err()
        || [&b.consumer, &b.subscriber, &b.kind]
            .iter()
            .any(|v| v.is_empty() || v.len() > 128 || v.chars().any(char::is_control))
    {
        return Err(invalid());
    }
    let inserted = sqlx::query(
        "INSERT INTO bindings(subscription,account,consumer,subscriber,rating_group,kind,unit)
                VALUES($1,$2,$3,$4,$5,$6,$7)
                ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(b.account)
    .bind(&b.consumer)
    .bind(&b.subscriber)
    .bind(b.rating_group)
    .bind(&b.kind)
    .bind(&b.unit)
    .execute(&s.pool)
    .await?;
    if inserted.rows_affected() > 0 {
        return Ok(StatusCode::NO_CONTENT);
    }
    let same = sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT
                FROM bindings
                WHERE subscription=$1 AND account=$2 AND consumer=$3 AND subscriber=$4 AND rating_group=$5 AND kind=$6 AND unit=$7)")
        .bind(id)
        .bind(b.account)
        .bind(b.consumer)
        .bind(b.subscriber)
        .bind(b.rating_group)
        .bind(b.kind)
        .bind(b.unit)
        .fetch_one(&s.pool).await?;
    if !same {
        return Err(Problem::conflict(
            "charging.binding",
            "Die Zuordnung ist bereits vergeben.",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn create(
    State(s): State<App>,
    Extension(c): Extension<Caller>,
    Body(r): Body<wire::Request>,
) -> Result<Response, Problem> {
    engine::invoke(&s, &c.name, None, "create", r).await
}
async fn update(
    State(s): State<App>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(r): Body<wire::Request>,
) -> Result<Response, Problem> {
    engine::invoke(&s, &c.name, Some(id), "update", r).await
}
async fn release(
    State(s): State<App>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(r): Body<wire::Request>,
) -> Result<Response, Problem> {
    engine::invoke(&s, &c.name, Some(id), "release", r).await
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
    wallet::rollover(&s).await?;
    sweep(&s).await?;
    Ok(clock(State(s)).await)
}
pub async fn sweep(s: &App) -> Result<(), Problem> {
    engine::sweep(s).await
}
/// Limits begin anew with each month, even without new use.
pub async fn rollover(s: &App) -> Result<(), Problem> {
    wallet::rollover(s).await
}
pub fn router(s: App, keys: Keys) -> Router {
    let mut r = Router::new()
        .route(BASE, post(create))
        .route(
            "/nchf-convergedcharging/v3/chargingdata/{id}/update",
            post(update),
        )
        .route(
            "/nchf-convergedcharging/v3/chargingdata/{id}/release",
            post(release),
        )
        .route("/charging-bindings/{id}", put(bind))
        .route("/charging-sessions", get(views::list))
        .route("/charging-sessions/{id}", get(views::detail))
        .route("/charging-metrics", get(views::metrics))
        .merge(wallet::router());
    if s.clock.is_test() {
        r = r.route("/clock", get(clock).put(set_clock));
    }
    let router = r
        .route_layer(middleware::from_fn_with_state(keys, require_key))
        .layer(middleware::map_response(|mut r: Response| async move {
            r.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("private, no-store"),
            );
            r
        }))
        .route(
            "/openapi.yaml",
            get(|| async { ([(header::CONTENT_TYPE, "application/yaml")], OPENAPI) }),
        )
        .with_state(s);
    telco_service::ops::instrument(router, "chargingd")
}
