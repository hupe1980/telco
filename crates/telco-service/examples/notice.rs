//! `notice`: a service built on `telco-service` without telco's domain. It publishes
//! service notices (planned works, an outage) as `de.example.notice.published`: its own
//! table, the event in the same transaction (the outbox), a cursor feed, Standard
//! Webhooks delivery to one subscriber, a key, RFC 9457 problems, probes and metrics.
//!
//! ```sh
//! NOTICE_DATABASE_URL=postgres://notice_owner:…@127.0.0.1/telco \
//! NOTICE_API_KEY=… NOTICE_SUBSCRIBER_URL=https://crm.example/hooks \
//! NOTICE_SUBSCRIBER_SECRET=whsec_… cargo run -p telco-service --example notice
//! ```
//!
//! Every secret may come from a file instead (`NOTICE_API_KEY_FILE`, …). It listens on
//! `127.0.0.1:9450` (`NOTICE_LISTEN`), probes and metrics on port 9550.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router, extract::State, middleware};
use serde_json::{Value, json};
use sqlx::PgPool;
use telco_service::auth::{Caller, Keys, require_key};
use telco_service::clock::{Clock, SystemClock};
use telco_service::delivery::{self, Subscriber};
use telco_service::extract::{Body, Params};
use telco_service::{db, facts, feed, ops, problem::Problem, provenance, webhook, webhooks};

const SOURCE: &str = "urn:example:notice";
/// The one type this service emits, outside telco's catalogue.
pub const PUBLISHED: feed::Declared = feed::Declared {
    name: "de.example.notice.published",
    dataschema: "https://example.com/schemas/notice/1.json",
    meaning: "A service notice was published.",
    route: "",
};
const SQL: &str = "
CREATE TABLE IF NOT EXISTS notices (
    id uuid PRIMARY KEY, title text NOT NULL CHECK (length(title) BETWEEN 1 AND 200),
    starts_on date NOT NULL, published_on date NOT NULL);
CREATE OR REPLACE FUNCTION notice_wake() RETURNS trigger LANGUAGE plpgsql AS
    $$ BEGIN PERFORM pg_notify('notice_events', ''); RETURN NULL; END $$;
DROP TRIGGER IF EXISTS notice_wake ON events;
CREATE TRIGGER notice_wake AFTER INSERT ON events FOR EACH STATEMENT EXECUTE FUNCTION notice_wake();";
/// The schema: the scaffold's history and delivery tables, and `notices`.
pub const SCHEMA: db::Schema = db::Schema {
    name: "notice",
    sql: &[SQL, delivery::SQL, webhooks::SQL],
    history: &["notices"],
};

/// What the service needs; it refuses to start without a key or a subscriber secret.
pub struct Config {
    database_url: String,
    /// Loopback unless `NOTICE_LISTEN` says otherwise.
    pub listen: SocketAddr,
    key: String,
    subscriber: Subscriber,
}

/// Reads `NOTICE_*` (each secret also from `<NAME>_FILE`); the error lists every gap.
///
/// # Errors
/// The missing or invalid variables, never a value.
pub fn config(vars: &BTreeMap<String, String>) -> Result<Config, Vec<String>> {
    let get = |name: &str| {
        vars.get(name).cloned().or_else(|| {
            let path = vars.get(&format!("{name}_FILE"))?;
            std::fs::read_to_string(path)
                .ok()
                .map(|s| s.trim().to_owned())
        })
    };
    let mut gaps = Vec::new();
    let mut need = |name: &str| {
        get(name).unwrap_or_else(|| {
            gaps.push(format!("{name} (or {name}_FILE) is required"));
            String::new()
        })
    };
    let (database_url, key, url) = (
        need("NOTICE_DATABASE_URL"),
        need("NOTICE_API_KEY"),
        need("NOTICE_SUBSCRIBER_URL"),
    );
    let secret = webhook::Secret::parse(&need("NOTICE_SUBSCRIBER_SECRET"));
    if key.len() < 16 {
        gaps.push("NOTICE_API_KEY must have at least 16 characters".into());
    }
    let listen = get("NOTICE_LISTEN")
        .unwrap_or_else(|| "127.0.0.1:9450".into())
        .parse();
    match (secret, listen) {
        (Ok(secret), Ok(listen)) if gaps.is_empty() => Ok(Config {
            database_url,
            listen,
            key,
            subscriber: Subscriber::configured(
                "subscriber".into(),
                url,
                secret,
                telco_service::filter::Filters::default(),
            ),
        }),
        (secret, listen) => {
            gaps.extend(
                secret
                    .err()
                    .map(|e| format!("NOTICE_SUBSCRIBER_SECRET: {e}")),
            );
            gaps.extend(
                listen
                    .err()
                    .map(|_| "NOTICE_LISTEN: an address such as 127.0.0.1:9450".into()),
            );
            Err(gaps)
        }
    }
}

#[derive(Clone)]
struct App {
    pool: PgPool,
    clock: Arc<dyn Clock>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NewNotice {
    title: String,
    starts_on: time::Date,
}

/// `POST /notices`: the notice and its event in one transaction, so neither exists alone.
async fn publish(
    State(s): State<App>,
    Body(n): Body<NewNotice>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    if n.title.trim().is_empty() || n.title.len() > 200 {
        return Err(
            Problem::invalid("notice.title", "Titel mit 1 bis 200 Zeichen angeben.")
                .pointer("/title"),
        );
    }
    let (id, today) = (uuid::Uuid::now_v7(), s.clock.today());
    let mut tx = provenance::begin(&s.pool).await?;
    sqlx::query("INSERT INTO notices (id, title, starts_on, published_on) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(n.title.trim())
        .bind(n.starts_on)
        .bind(today)
        .execute(&mut *tx)
        .await?;
    // Ids and dates only: the title stays in the service, the subscriber reads it by id.
    let data = json!({ "id": id, "starts_on": n.starts_on });
    let subject = Some(format!("notice/{id}"));
    let emitted = facts::Emitted {
        declared: &PUBLISHED,
        partitionkey: subject.clone(),
        subject,
        data: &data,
        business_date: today,
    };
    facts::emit(&mut tx, emitted).await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "published_on": today })),
    ))
}

/// `GET /events`: the feed every subscriber can also pull, with `after` and `filter`.
async fn events(
    State(s): State<App>,
    axum::Extension(c): axum::Extension<Caller>,
    Params(q): Params<feed::FeedQuery>,
) -> Result<Json<feed::Feed>, Problem> {
    Ok(Json(feed::page(&s.pool, SOURCE, &q, &c).await?))
}

/// The service's routes behind its key, instrumented and with provenance.
pub fn router(pool: PgPool, clock: Arc<dyn Clock>, keys: Keys) -> Router {
    let app = Router::new()
        .route("/notices", axum::routing::post(publish))
        .route("/events", get(events))
        .route_layer(middleware::from_fn_with_state(keys, require_key))
        .layer(middleware::from_fn(provenance::layer))
        .with_state(App { pool, clock });
    ops::instrument(app, "notice")
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    telco_service::telemetry::init();
    let cfg = match config(&std::env::vars().collect()) {
        Ok(c) => c,
        Err(gaps) => {
            for g in &gaps {
                eprintln!("config: {g}");
            }
            return std::process::ExitCode::from(2);
        }
    };
    match run(cfg).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "notice stopped");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(cfg: Config) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let options: sqlx::postgres::PgConnectOptions = cfg.database_url.parse()?;
    let owner = db::connect_plain(options.clone()).await?;
    db::migrate(&owner, &SCHEMA, options.get_username()).await?;
    let pool = db::connect(options, SCHEMA.name).await?;
    let keys = Keys::operator(&cfg.key);
    let hub = Arc::new(webhooks::Hub::new(
        SOURCE,
        vec![cfg.subscriber],
        None,
        keys.clone(),
        false,
    ));
    tokio::spawn(delivery::run(pool.clone(), hub, "notice_events"));
    ops::spawn(
        ops::address(cfg.listen, None)?,
        "notice",
        Some(pool.clone()),
    )
    .await?;
    let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
    tracing::info!(listen = %cfg.listen, "notice listening");
    axum::serve(listener, router(pool, Arc::new(SystemClock), keys)).await?;
    Ok(())
}
