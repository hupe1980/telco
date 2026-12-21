//! Webhooks as an API: an integration subscribes itself, tests the endpoint, reads what
//! was delivered and replays what it missed.
//!
//! - **Secrets are derived, never stored**: `whsec_` + base64 of
//!   HMAC-SHA256(`TELCO_WEBHOOK_KEY`, source ‖ name ‖ creation time). Returned once, at
//!   creation; a deleted and re-created webhook gets a new one.
//! - **Owned by the creating key**: an integration key sees and manages its own webhooks
//!   only; deliveries carry only types within the owner's scope, narrowed by the
//!   webhook's Subscriptions API filters.
//! - **Public endpoints only** outside development: `https`, and an address that is not
//!   private, loopback or link-local — checked at creation and again by the resolver of
//!   every delivery, so a name that later points inward is not followed.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::auth::{Caller, Keys};
use crate::delivery::{self, Subscriber};
use crate::extract::Body;
use crate::problem::Problem;
use crate::webhook::Secret;

/// The tables every service with webhooks has.
pub const SQL: &str = r"
CREATE TABLE IF NOT EXISTS webhooks (
    name        text PRIMARY KEY CHECK (name ~ '^[a-z][a-z0-9-]{0,31}$'),
    url         text NOT NULL CHECK (length(url) <= 2048),
    filters     jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(filters) = 'array'),
    owner       text NOT NULL,
    created_at  timestamptz NOT NULL
);
CREATE TABLE IF NOT EXISTS delivery_attempts (
    id          bigserial PRIMARY KEY,
    subscriber  text NOT NULL,
    seq         bigint NOT NULL,
    type        text NOT NULL,
    at          timestamptz NOT NULL,
    status      integer,
    error       text,
    ms          integer NOT NULL
);
CREATE INDEX IF NOT EXISTS delivery_attempts_by_subscriber ON delivery_attempts (subscriber, id DESC);
";

/// How many webhooks one key may own.
pub const PER_KEY: i64 = 20;
/// How long delivery attempts are kept.
pub const KEEP_ATTEMPTS: Duration = Duration::from_secs(30 * 24 * 3600);

/// The master key webhook secrets are derived from (`TELCO_WEBHOOK_KEY`, ≥ 32 bytes).
#[derive(Clone)]
pub struct WebhookKey(Arc<Vec<u8>>);

impl WebhookKey {
    /// The key from its configured text; the error names the rule, never the value.
    ///
    /// # Errors
    /// When shorter than 32 bytes.
    pub fn parse(s: &str) -> Result<Self, String> {
        if s.len() < 32 {
            return Err("TELCO_WEBHOOK_KEY must have at least 32 characters".to_owned());
        }
        Ok(Self(Arc::new(s.as_bytes().to_vec())))
    }

    /// The secret of the webhook `name` of `source`, created at `created` (Unix seconds).
    pub fn derive(&self, source: &str, name: &str, created: i64) -> Secret {
        // HMAC accepts a key of any length.
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&self.0) else {
            unreachable!("HMAC takes any key length")
        };
        mac.update(format!("telco-webhook\n{source}\n{name}\n{created}").as_bytes());
        let b64 = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        // A derived 32-byte key always parses.
        Secret::parse(&format!("whsec_{b64}")).unwrap_or_else(|_| unreachable!("32 bytes"))
    }
}

impl std::fmt::Debug for WebhookKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookKey([redacted])")
    }
}

/// Whether an address is one a webhook may reach outside development.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80)
        }
    }
}

/// A DNS resolver that answers only public addresses: a name that resolves inward is
/// refused when the delivery connects, not only when the webhook was created.
#[derive(Debug, Clone, Copy)]
pub struct PublicOnly;

/// A webhook's host resolved to no public address; the delivery attempt logs
/// `address-not-public`.
#[derive(Debug)]
pub struct NotPublic;

impl std::fmt::Display for NotPublic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the name resolves to no public address")
    }
}

impl std::error::Error for NotPublic {}

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| is_public(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(Box::new(NotPublic) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Everything delivery needs: the source, the configured subscribers, the master key,
/// the keys (for each webhook's owner), the clients and whether private addresses are
/// allowed (development and tests).
#[derive(Clone)]
pub struct Hub {
    /// The emitting service's catalogue source (`urn:telco:contractd`): its identity,
    /// from which webhook secrets are derived.
    pub service: &'static str,
    /// The `source` its events carry: the catalogue's, or under `TELCO_SOURCE`.
    pub source: String,
    /// `TELCO_SOURCE`, the tenant's prefix of every telco service's source.
    pub tenant: Option<String>,
    /// Subscribers from the environment (billd for contractd); read-only here.
    pub configured: Vec<Subscriber>,
    /// The master key; without it the webhooks API answers 503.
    pub key: Option<WebhookKey>,
    /// The configured keys, to scope each webhook by its owner.
    pub keys: Keys,
    /// Whether webhooks may reach private addresses and plain http.
    pub allow_private: bool,
    /// The client for configured subscribers.
    pub client: reqwest::Client,
    /// The client for webhooks: no redirects, public addresses only outside development.
    pub public_client: reqwest::Client,
}

impl Hub {
    /// A hub; the webhook client resolves public addresses only unless `allow_private`.
    pub fn new(
        source: &'static str,
        configured: Vec<Subscriber>,
        key: Option<WebhookKey>,
        keys: Keys,
        allow_private: bool,
    ) -> Self {
        let mut b = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        if !allow_private {
            b = b.dns_resolver(Arc::new(PublicOnly));
        }
        Self {
            service: source,
            source: source.to_owned(),
            tenant: None,
            configured,
            key,
            keys,
            allow_private,
            client: delivery::client(),
            public_client: b.build().unwrap_or_default(),
        }
    }

    /// The hub with its events' `source` under `base` (`TELCO_SOURCE`), if configured.
    #[must_use]
    pub fn with_source(mut self, base: Option<&str>) -> Self {
        self.source = crate::source::of(base, self.service);
        self.tenant = base.map(str::to_owned);
        self
    }

    /// The `source` another telco service's events carry in this deployment.
    pub fn source_of(&self, catalogue: &str) -> String {
        crate::source::of(self.tenant.as_deref(), catalogue)
    }

    fn configured(&self, name: &str) -> bool {
        self.configured.iter().any(|s| s.name == name)
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    name: String,
    url: String,
    filters: Value,
    owner: String,
    created_at: OffsetDateTime,
}

impl Row {
    fn subscriber(&self, hub: &Hub) -> Option<Subscriber> {
        let key = hub.key.as_ref()?;
        // A webhook whose key is gone delivers nothing: no owner, no scope.
        let owner = hub
            .keys
            .named(&self.owner)
            .or_else(|| hub.keys.0.is_empty().then(Caller::development))?;
        if crate::auth::forbidden(owner.role, &axum::http::Method::GET, "/events") {
            return None;
        }
        // Stored filters were parsed before insert; one that no longer parses delivers
        // nothing rather than everything.
        let filters = crate::filter::from_value(&self.filters)
            .inspect_err(|e| tracing::error!(webhook = %self.name, error = %e, "stored filters do not parse"))
            .ok()?;
        Some(Subscriber {
            name: self.name.clone(),
            url: self.url.clone(),
            secret: key.derive(hub.service, &self.name, self.created_at.unix_timestamp()),
            filters,
            scope: owner.scope,
            public: true,
        })
    }
}

/// Every subscriber a drain sends to: the configured ones and the webhooks.
pub async fn subscribers(pool: &PgPool, hub: &Hub) -> Result<Vec<Subscriber>, sqlx::Error> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT name, url, filters, owner, created_at FROM webhooks ORDER BY name")
            .fetch_all(pool)
            .await?;
    Ok(hub
        .configured
        .iter()
        .cloned()
        .chain(rows.iter().filter_map(|r| r.subscriber(hub)))
        .collect())
}

/// A webhook URL a key may register.
///
/// # Errors
/// `webhook.url-forbidden` naming why.
pub fn check_url(url: &str, allow_private: bool) -> Result<(), Problem> {
    let refuse = |why: &str| {
        Problem::invalid("webhook.url-forbidden", format!("the webhook URL {why}"))
            .fix("give an https URL on a public host")
    };
    let parsed = reqwest::Url::parse(url).map_err(|_| refuse("is not a URL"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(refuse("must be https"));
    }
    if parsed.scheme() == "http" && !allow_private {
        return Err(refuse("must be https"));
    }
    if parsed.username() != "" || parsed.password().is_some() {
        return Err(refuse("may not carry credentials"));
    }
    let host = parsed.host_str().ok_or_else(|| refuse("has no host"))?;
    let literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .ok();
    if !allow_private {
        if literal.is_some_and(|ip| !is_public(ip)) || host.eq_ignore_ascii_case("localhost") {
            return Err(refuse("points to a private address"));
        }
        // A single-label name is an internal service name (`contractd`, `db`).
        if literal.is_none() && !host.contains('.') {
            return Err(refuse("names an internal host"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewWebhook {
    name: String,
    url: String,
    #[serde(default)]
    filters: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replay {
    after: i64,
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Attempt {
    seq: i64,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    kind: String,
    #[serde(serialize_with = "rfc3339")]
    at: OffsetDateTime,
    status: Option<i32>,
    error: Option<String>,
    ms: i32,
}

fn rfc3339<S: serde::Serializer>(t: &OffsetDateTime, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(
        &t.format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default(),
    )
}

type St = State<(PgPool, Arc<Hub>)>;

fn not_found() -> Problem {
    Problem::not_found("webhook")
}

fn need_key(hub: &Hub) -> Result<&WebhookKey, Problem> {
    hub.key.as_ref().ok_or_else(|| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "webhook.unconfigured",
            "webhooks need TELCO_WEBHOOK_KEY",
        )
        .fix("set TELCO_WEBHOOK_KEY (at least 32 characters) on the service")
    })
}

/// The row of `name` if `caller` may see it.
async fn visible(pool: &PgPool, caller: &Caller, name: &str) -> Result<Row, Problem> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT name, url, filters, owner, created_at FROM webhooks WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(r) if caller.is_operator() || r.owner == caller.name => Ok(r),
        _ => Err(not_found()),
    }
}

async fn view(pool: &PgPool, r: &Row) -> Result<Value, Problem> {
    let backlog = delivery::backlog(pool).await?;
    let b = backlog.iter().find(|b| b.subscriber == r.name);
    Ok(json!({
        "name": r.name, "url": r.url, "filters": r.filters, "owner": r.owner,
        "created_at": r.created_at.format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "configured": false,
        "pending": b.map_or(0, |b| b.pending), "attempts": b.map_or(0, |b| b.attempts),
        "last_error": b.and_then(|b| b.last_error.clone()), "paused": b.is_some_and(|b| b.paused),
    }))
}

async fn create(
    State((pool, hub)): St,
    Extension(caller): Extension<Caller>,
    Body(n): Body<NewWebhook>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let key = need_key(&hub)?;
    if !delivery::is_name(&n.name) {
        return Err(Problem::invalid(
            "request.invalid",
            "the name must be [a-z][a-z0-9-]{0,31}",
        ));
    }
    if hub.configured(&n.name) {
        return Err(Problem::conflict(
            "webhook.exists",
            format!("{} is a configured subscriber", n.name),
        ));
    }
    check_url(&n.url, hub.allow_private)?;
    let filters = match &n.filters {
        None => crate::filter::Filters::default(),
        Some(v) => {
            crate::filter::from_value(v).map_err(|e| e.problem("webhook.filters", "/filters"))?
        }
    };
    let filters = crate::filter::canonical(&filters);
    let owned: i64 = sqlx::query_scalar("SELECT count(*) FROM webhooks WHERE owner = $1")
        .bind(&caller.name)
        .fetch_one(&pool)
        .await?;
    if owned >= PER_KEY {
        return Err(Problem::conflict(
            "webhook.limit",
            format!("a key may own at most {PER_KEY} webhooks"),
        ));
    }
    let created = crate::clock::wall_time();
    let mut tx = pool.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO webhooks (name, url, filters, owner, created_at) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(&n.name)
    .bind(&n.url)
    .bind(&filters)
    .bind(&caller.name)
    .bind(created)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(Problem::conflict(
            "webhook.exists",
            format!("a webhook named {} exists", n.name),
        ));
    }
    // A new webhook starts at now: it gets what happens next; replay reaches back.
    sqlx::query(
        "INSERT INTO deliveries (subscriber, after) VALUES ($1, COALESCE((SELECT max(seq) FROM events), 0))
         ON CONFLICT (subscriber) DO UPDATE SET after = EXCLUDED.after, attempts = 0, next_at = NULL,
             last_error = NULL, paused = false",
    )
    .bind(&n.name)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let secret = key.derive(hub.service, &n.name, created.unix_timestamp());
    tracing::info!(webhook = %n.name, owner = %caller.name, "webhook created");
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "name": n.name, "url": n.url, "filters": filters, "owner": caller.name,
            "secret": secret.reveal(),
            "note": "the secret is shown once; verify deliveries with any Standard Webhooks library",
        })),
    ))
}

async fn list(
    State((pool, hub)): St,
    Extension(caller): Extension<Caller>,
) -> Result<Json<Value>, Problem> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT name, url, filters, owner, created_at FROM webhooks ORDER BY name")
            .fetch_all(&pool)
            .await?;
    let mut out = Vec::new();
    if caller.is_operator() {
        let backlog = delivery::backlog(&pool).await?;
        for s in &hub.configured {
            let b = backlog.iter().find(|b| b.subscriber == s.name);
            out.push(json!({
                "name": s.name, "url": crate::config::redact_url(&s.url), "filters": crate::filter::canonical(&s.filters), "owner": null,
                "configured": true, "pending": b.map_or(0, |b| b.pending), "attempts": b.map_or(0, |b| b.attempts),
                "last_error": b.and_then(|b| b.last_error.clone()), "paused": b.is_some_and(|b| b.paused),
            }));
        }
    }
    for r in rows
        .iter()
        .filter(|r| caller.is_operator() || r.owner == caller.name)
    {
        out.push(view(&pool, r).await?);
    }
    Ok(Json(Value::Array(out)))
}

async fn one(
    State((pool, _)): St,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Result<Json<Value>, Problem> {
    let r = visible(&pool, &caller, &name).await?;
    Ok(Json(view(&pool, &r).await?))
}

async fn delete(
    State((pool, hub)): St,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Result<StatusCode, Problem> {
    if hub.configured(&name) {
        return Err(Problem::conflict(
            "webhook.configured",
            format!("{name} is configured on the service, not through the API"),
        ));
    }
    visible(&pool, &caller, &name).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM webhooks WHERE name = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM deliveries WHERE subscriber = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM delivery_attempts WHERE subscriber = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(webhook = %name, by = %caller.name, "webhook deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// Sends a `de.telco.test.ping` now and answers what the endpoint said.
async fn test(
    State((pool, hub)): St,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Result<Json<Value>, Problem> {
    need_key(&hub)?;
    let r = visible(&pool, &caller, &name).await?;
    let s = r.subscriber(&hub).ok_or_else(|| {
        Problem::conflict(
            "webhook.orphaned",
            "the key that owns this webhook is no longer configured",
        )
    })?;
    let payload = telco_events::Payload::of(&telco_events::test::Ping {
        webhook: name.clone(),
    });
    let now = crate::clock::wall_time();
    let id = uuid::Uuid::now_v7().to_string();
    let p = crate::provenance::current();
    let r = telco_events::envelope::Required {
        source: &hub.source,
        id: &id,
        time: now,
        business_date: now.date(),
        correlation: p.as_ref().map(|p| telco_events::envelope::Correlation {
            correlationid: &p.correlationid,
            causationid: &p.causationid,
        }),
        actor: p
            .as_ref()
            .and_then(|p| p.authid.as_deref())
            .map(telco_events::envelope::Actor::ApiKey),
    };
    let event = telco_events::envelope::Envelope::new(&payload, &format!("webhook/{name}"), r)
        .build()
        .map_err(|e| Problem::invalid("request.invalid", e.to_string()))?;
    let outcome = delivery::deliver(&pool, &hub, &s, &event, 0).await?;
    Ok(Json(json!({
        "delivered": outcome.status.is_some_and(|c| (200..300).contains(&c)),
        "status": outcome.status, "error": outcome.error, "ms": outcome.ms,
    })))
}

async fn deliveries(
    State((pool, _)): St,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Query(q): Query<Limit>,
) -> Result<Json<Vec<Attempt>>, Problem> {
    visible(&pool, &caller, &name).await?;
    let rows: Vec<Attempt> = sqlx::query_as(
        "SELECT seq, type, at, status, error, ms FROM delivery_attempts WHERE subscriber = $1
         ORDER BY id DESC LIMIT $2",
    )
    .bind(&name)
    .bind(q.limit.unwrap_or(50).clamp(1, 500))
    .fetch_all(&pool)
    .await?;
    Ok(Json(rows))
}

/// Moves the cursor back to `after` and resumes: everything since is delivered again.
async fn replay(
    State((pool, _)): St,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Body(r): Body<Replay>,
) -> Result<Json<Value>, Problem> {
    visible(&pool, &caller, &name).await?;
    if r.after < 0 {
        return Err(Problem::invalid(
            "request.invalid",
            "after: a feed position, 0 for the beginning",
        ));
    }
    sqlx::query(
        "UPDATE deliveries SET after = LEAST(after, $2), attempts = 0, next_at = NULL, last_error = NULL,
             paused = false WHERE subscriber = $1",
    )
    .bind(&name)
    .bind(r.after)
    .execute(&pool)
    .await?;
    tracing::info!(webhook = %name, after = r.after, by = %caller.name, "webhook replayed");
    Ok(Json(json!({ "name": name, "after": r.after })))
}

/// The webhook routes, behind the service's key layer.
pub fn routes(pool: PgPool, hub: Arc<Hub>) -> Router {
    Router::new()
        .route("/webhooks", post(create).get(list))
        .route("/webhooks/{name}", get(one).delete(delete))
        .route("/webhooks/{name}/test", post(test))
        .route("/webhooks/{name}/deliveries", get(deliveries))
        .route("/webhooks/{name}/replay", post(replay))
        .with_state((pool, hub))
}

/// The routes [`routes`] serves, for each service's route table.
pub const ROUTES: &[(&str, &str)] = &[
    ("POST", "/webhooks"),
    ("GET", "/webhooks"),
    ("GET", "/webhooks/{name}"),
    ("DELETE", "/webhooks/{name}"),
    ("POST", "/webhooks/{name}/test"),
    ("GET", "/webhooks/{name}/deliveries"),
    ("POST", "/webhooks/{name}/replay"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_and_internal_names_are_refused_outside_development() {
        for bad in [
            "http://hooks.example/x",
            "https://127.0.0.1/x",
            "https://10.1.2.3/x",
            "https://169.254.169.254/latest",
            "https://[::1]/x",
            "https://[fd00::1]/x",
            "https://100.64.0.1/x",
            "https://contractd:9401/inbox",
            "https://localhost/x",
            "https://user:pw@hooks.example/x",
            "ftp://hooks.example/x",
        ] {
            assert!(check_url(bad, false).is_err(), "{bad}");
        }
        assert!(check_url("https://hooks.example/telco", false).is_ok());
        assert!(check_url("https://8.8.8.8/x", false).is_ok());
        assert!(check_url("http://127.0.0.1:9199/", true).is_ok());
    }

    #[tokio::test]
    async fn a_name_that_resolves_inward_is_refused_when_delivering() {
        use reqwest::dns::Resolve;
        let name: reqwest::dns::Name = "localhost".parse().unwrap();
        assert!(
            PublicOnly.resolve(name).await.is_err(),
            "localhost resolves to loopback only"
        );
        // The whole client: a delivery to a name that points inward never connects.
        let hub = Hub::new("urn:telco:billd", Vec::new(), None, Keys::default(), false);
        let err = hub
            .public_client
            .get("http://localhost:1/")
            .send()
            .await
            .unwrap_err();
        assert!(!err.is_status(), "refused before any response");
        assert!(
            crate::delivery::refused_address(&err),
            "the attempt names why: {err}"
        );
    }

    #[test]
    fn a_webhook_whose_key_is_gone_delivers_nothing() {
        let key = WebhookKey::parse("a-master-key-of-at-least-32-chars!").ok();
        let row = Row {
            name: "crm-hook".into(),
            url: "https://crm.example/telco".into(),
            filters: json!([]),
            owner: "crm".into(),
            created_at: OffsetDateTime::UNIX_EPOCH,
        };
        let with =
            |keys: Keys| Hub::new("urn:telco:contractd", Vec::new(), key.clone(), keys, false);
        let crm = Keys(Arc::new(vec![crate::auth::Key {
            name: "crm".into(),
            role: crate::auth::Role::Integration,
            secret: "fedcba9876543210".into(),
            scope: crate::filter::Scope::of(&["de.telco.contract."]),
        }]));
        for role in [
            crate::auth::Role::UsageReader(uuid::Uuid::nil()),
            crate::auth::Role::UsageReader(uuid::Uuid::nil()),
            crate::auth::Role::Customer(uuid::Uuid::nil()),
            crate::auth::Role::Carrier,
            crate::auth::Role::PrepaidOss,
            crate::auth::Role::Switch,
            crate::auth::Role::Field,
        ] {
            let mut restricted = crm.0.as_ref().clone();
            restricted[0].role = role;
            assert!(row.subscriber(&with(Keys(Arc::new(restricted)))).is_none());
        }
        let s = row.subscriber(&with(crm)).expect("the owner is configured");
        assert_eq!(
            s.scope.entries(),
            ["de.telco.contract."],
            "scoped by its owner"
        );
        assert!(
            row.subscriber(&with(Keys::operator("0123456789abcdef")))
                .is_none(),
            "owner removed"
        );
    }

    #[test]
    fn secrets_are_derived_per_source_name_and_creation() {
        let k = WebhookKey::parse("a-master-key-of-at-least-32-chars!").unwrap();
        let a = k.derive("urn:telco:billd", "crm", 1);
        assert_eq!(a, k.derive("urn:telco:billd", "crm", 1));
        assert_ne!(a, k.derive("urn:telco:billd", "crm", 2));
        assert_ne!(a, k.derive("urn:telco:contractd", "crm", 1));
        assert!(a.reveal().starts_with("whsec_"));
        assert!(WebhookKey::parse("short").is_err());
    }
}
