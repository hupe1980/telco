//! Delivery: a service's events, in order, to each configured subscriber, signed per
//! Standard Webhooks.
//!
//! One cursor per subscriber (the last delivered feed position) moves only after a 2xx, so
//! nothing is skipped and order holds. A failure stops that subscriber and retries with
//! back-off (1 s doubling, at most five minutes); a 410 pauses it until an operator
//! resets it. An advisory lock per subscriber keeps two instances from sending at once.
//! Times here are wall-clock transport times, never business dates.

use std::time::Duration;

use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::webhook::{self, Secret};

/// The table every sending service has.
pub const SQL: &str = r"
CREATE TABLE IF NOT EXISTS deliveries (
    subscriber  text PRIMARY KEY CHECK (subscriber ~ '^[a-z][a-z0-9-]{0,31}$'),
    after       bigint NOT NULL DEFAULT 0 CHECK (after >= 0),
    attempts    integer NOT NULL DEFAULT 0,
    next_at     timestamptz,
    last_error  text,
    paused      boolean NOT NULL DEFAULT false
);
";

/// Where a service's events go.
#[derive(Clone)]
pub struct Subscriber {
    /// `[a-z][a-z0-9-]{0,31}`.
    pub name: String,
    /// The receiving URL.
    pub url: String,
    /// The signing secret.
    pub secret: Secret,
    /// Subscriptions API filters; all must match, none means every event.
    pub filters: crate::filter::Filters,
    /// The owner's scope (a webhook's key); empty means every type.
    pub scope: crate::filter::Scope,
    /// A webhook created through the API: sent by the public-only client.
    pub public: bool,
}

impl Subscriber {
    /// A subscriber from the service's configuration.
    pub fn configured(
        name: String,
        url: String,
        secret: Secret,
        filters: crate::filter::Filters,
    ) -> Self {
        Self {
            name,
            url,
            secret,
            filters,
            scope: crate::filter::Scope::ALL,
            public: false,
        }
    }

    /// Whether `event` goes to this subscriber: within the owner's scope and matching
    /// every filter.
    pub fn wants(&self, event: &crate::filter::Event) -> bool {
        crate::filter::wants(&self.scope, &self.filters, event)
    }
}

impl std::fmt::Debug for Subscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscriber")
            .field("name", &self.name)
            .field("url", &crate::config::redact_url(&self.url))
            .field("filters", &self.filters.to_string())
            .finish_non_exhaustive()
    }
}

/// Whether `name` is a valid subscriber name.
pub fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// What one drain did.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
pub struct Drained {
    /// Events delivered (2xx).
    pub delivered: u32,
    /// Subscribers that are not caught up afterwards.
    pub behind: Vec<String>,
}

/// One subscriber's state, for health.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Backlog {
    /// The subscriber.
    pub subscriber: String,
    /// Events not yet delivered.
    pub pending: i64,
    /// Consecutive failures.
    pub attempts: i32,
    /// The last failure: a status or an error kind, never a secret.
    pub last_error: Option<String>,
    /// Paused after a 410.
    pub paused: bool,
}

/// The backlog of every subscriber.
pub async fn backlog(pool: &PgPool) -> Result<Vec<Backlog>, sqlx::Error> {
    sqlx::query_as(
        "SELECT d.subscriber,
                GREATEST(COALESCE((SELECT max(seq) FROM events), 0) - d.after, 0) AS pending,
                d.attempts, d.last_error, d.paused
         FROM deliveries d ORDER BY d.subscriber",
    )
    .fetch_all(pool)
    .await
}

fn backoff(attempts: i32) -> Duration {
    let exp = u32::try_from(attempts.clamp(0, 9)).unwrap_or(9);
    Duration::from_secs((1_u64 << exp).min(300))
}

/// A client for deliveries and reads: rustls, a ten-second timeout, no redirects.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

/// How often, and how far apart, a forced drain tries a subscriber's lock: about 10 s.
const LOCK_TRIES: u32 = 200;
const LOCK_RETRY: Duration = Duration::from_millis(50);

/// Delivers pending events of `source` to every subscriber, in order, until each is
/// caught up or fails. With `force`, a subscriber waiting out its back-off is tried now
/// and a worker sending right now is waited for, up to about 10 s (a test clock's drain).
pub async fn drain(
    pool: &PgPool,
    hub: &crate::webhooks::Hub,
    force: bool,
) -> Result<Drained, sqlx::Error> {
    let mut out = Drained::default();
    for s in crate::webhooks::subscribers(pool, hub).await? {
        let caught_up = drain_one(pool, hub, &s, force, &mut out.delivered).await?;
        if !caught_up {
            out.behind.push(s.name.clone());
        }
    }
    Ok(out)
}

#[derive(sqlx::FromRow)]
struct Cursor {
    after: i64,
    attempts: i32,
    next_at: Option<OffsetDateTime>,
    paused: bool,
}

/// Returns whether the subscriber is caught up.
async fn drain_one(
    pool: &PgPool,
    hub: &crate::webhooks::Hub,
    s: &Subscriber,
    force: bool,
    delivered: &mut u32,
) -> Result<bool, sqlx::Error> {
    sqlx::query("INSERT INTO deliveries (subscriber) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(&s.name)
        .execute(pool)
        .await?;
    let mut conn = pool.acquire().await?;
    // A forced drain (the test clock) waits a while for a worker that is sending right
    // now, so it answers once the day's events are out; the scheduled worker never waits.
    let tries = if force { LOCK_TRIES } else { 1 };
    let mut locked = false;
    for n in 0..tries {
        if n > 0 {
            tokio::time::sleep(LOCK_RETRY).await;
        }
        locked = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext('delivery:' || $1))")
            .bind(&s.name)
            .fetch_one(&mut *conn)
            .await?;
        if locked {
            break;
        }
    }
    if !locked {
        // Another instance is sending to this subscriber right now.
        return Ok(false);
    }
    let result = send(&mut conn, pool, hub, s, force, delivered).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('delivery:' || $1))")
        .bind(&s.name)
        .execute(&mut *conn)
        .await;
    result
}

async fn send(
    conn: &mut sqlx::PgConnection,
    pool: &PgPool,
    hub: &crate::webhooks::Hub,
    s: &Subscriber,
    force: bool,
    delivered: &mut u32,
) -> Result<bool, sqlx::Error> {
    let cursor: Cursor = sqlx::query_as(
        "SELECT after, attempts, next_at, paused FROM deliveries WHERE subscriber = $1",
    )
    .bind(&s.name)
    .fetch_one(&mut *conn)
    .await?;
    if cursor.paused {
        return Ok(false);
    }
    if !force
        && cursor
            .next_at
            .is_some_and(|t| t > crate::clock::wall_time())
    {
        return Ok(false);
    }
    let mut after = cursor.after;
    let mut attempts = cursor.attempts;
    loop {
        let batch = crate::feed::events_on(&mut *conn, &hub.source, after, 100).await?;
        if batch.is_empty() {
            return Ok(true);
        }
        for (seq, event) in batch {
            if s.wants(&event) {
                let outcome = deliver(pool, hub, s, &event, seq).await?;
                match outcome.failure() {
                    None => *delivered += 1,
                    Some(Failure { error, gone }) => {
                        attempts += 1;
                        let next = crate::clock::wall_time() + backoff(attempts);
                        sqlx::query(
                            "UPDATE deliveries SET attempts = $2, next_at = $3, last_error = $4,
                             paused = $5 WHERE subscriber = $1",
                        )
                        .bind(&s.name)
                        .bind(attempts)
                        .bind(next)
                        .bind(&error)
                        .bind(gone)
                        .execute(&mut *conn)
                        .await?;
                        tracing::warn!(subscriber = %s.name, error, "delivery failed");
                        return Ok(false);
                    }
                }
            }
            after = seq;
            attempts = 0;
            sqlx::query(
                "UPDATE deliveries SET after = $2, attempts = 0, next_at = NULL, last_error = NULL
                 WHERE subscriber = $1",
            )
            .bind(&s.name)
            .bind(after)
            .execute(&mut *conn)
            .await?;
        }
    }
}

struct Failure {
    error: String,
    gone: bool,
}

/// What one delivery attempt got: the endpoint's status, or the kind of error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The HTTP status, if the endpoint answered.
    pub status: Option<u16>,
    /// The kind of failure (`timeout`, `connect`, `status 500`), never a URL or secret.
    pub error: Option<String>,
    /// How long it took, in milliseconds.
    pub ms: i32,
}

impl Outcome {
    fn failure(&self) -> Option<Failure> {
        match self.status {
            Some(c) if (200..300).contains(&c) => None,
            Some(c) => Some(Failure {
                error: format!("status {c}"),
                gone: c == 410,
            }),
            None => Some(Failure {
                error: self.error.clone().unwrap_or_else(|| "request".into()),
                gone: false,
            }),
        }
    }
}

/// Posts one event to one subscriber and logs the attempt.
///
/// # Errors
/// Only the database's: an unreachable endpoint is an [`Outcome`], not an error.
pub async fn deliver(
    pool: &PgPool,
    hub: &crate::webhooks::Hub,
    s: &Subscriber,
    event: &crate::filter::Event,
    seq: i64,
) -> Result<Outcome, sqlx::Error> {
    let client = if s.public {
        &hub.public_client
    } else {
        &hub.client
    };
    // Transport time for the log, read from the scaffold's one wall clock.
    let started = crate::clock::wall_time();
    let result = post(client, s, event).await;
    let ms = i32::try_from((crate::clock::wall_time() - started).whole_milliseconds())
        .unwrap_or(i32::MAX);
    let outcome = match result {
        Ok(status) => Outcome {
            status: Some(status),
            error: None,
            ms,
        },
        Err(error) => Outcome {
            status: None,
            error: Some(error),
            ms,
        },
    };
    sqlx::query(
        "INSERT INTO delivery_attempts (subscriber, seq, type, at, status, error, ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&s.name)
    .bind(seq)
    .bind(event.ty())
    .bind(started)
    .bind(outcome.status.map(i32::from))
    .bind(&outcome.error)
    .bind(outcome.ms)
    .execute(pool)
    .await?;
    Ok(outcome)
}

/// The status the endpoint answered, or the kind of error.
/// Whether the public-only resolver refused the host, somewhere down the error chain.
pub(crate) fn refused_address(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if err.is::<crate::webhooks::NotPublic>() {
            return true;
        }
        cur = err.source();
    }
    false
}

async fn post(
    client: &reqwest::Client,
    s: &Subscriber,
    event: &crate::filter::Event,
) -> Result<u16, String> {
    let body = cloudevents_kit::json::to_vec(event);
    let id = event.id().to_owned();
    let ts = webhook::now_unix();
    let res = client
        .post(&s.url)
        .header("content-type", "application/cloudevents+json")
        .header(webhook::ID, &id)
        .header(webhook::TIMESTAMP, ts.to_string())
        .header(webhook::SIGNATURE, webhook::sign(&s.secret, &id, ts, &body))
        .body(body)
        .send()
        .await
        .map_err(|e| {
            // The kind of error only: a reqwest error may carry the URL.
            if refused_address(&e) {
                "address-not-public".to_owned()
            } else if e.is_timeout() {
                "timeout".to_owned()
            } else if e.is_connect() {
                "connect".to_owned()
            } else {
                "request".to_owned()
            }
        })?;
    Ok(res.status().as_u16())
}

/// Drains every second, and at once when the service's events trigger notifies
/// `channel` (`LISTEN`), until the process ends.
pub async fn run(pool: PgPool, hub: std::sync::Arc<crate::webhooks::Hub>, channel: &'static str) {
    let mut listener = match sqlx::postgres::PgListener::connect_with(&pool).await {
        Ok(mut l) => l.listen(channel).await.is_ok().then_some(l),
        Err(_) => None,
    };
    let mut ticks: u32 = 0;
    loop {
        if let Err(e) = drain(&pool, &hub, false).await {
            tracing::error!(error = %e, "delivery pass failed");
        }
        // Once an hour: forget attempts older than the log keeps.
        ticks = ticks.wrapping_add(1);
        if ticks % 3600 == 1 {
            let cutoff = crate::clock::wall_time() - crate::webhooks::KEEP_ATTEMPTS;
            if let Err(e) = sqlx::query("DELETE FROM delivery_attempts WHERE at < $1")
                .bind(cutoff)
                .execute(&pool)
                .await
            {
                tracing::warn!(error = %e, "pruning delivery attempts failed");
            }
            if let Err(e) = crate::idempotency::prune(&pool).await {
                tracing::warn!(error = %e, "pruning idempotency keys failed");
            }
        }
        let tick = tokio::time::sleep(Duration::from_secs(1));
        match listener.as_mut() {
            Some(l) => {
                tokio::select! {
                    () = tick => {}
                    _ = l.recv() => {}
                }
            }
            None => tick.await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_to_five_minutes() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(20), Duration::from_secs(300));
    }

    #[test]
    fn names_are_plain() {
        assert!(is_name("billd"));
        assert!(is_name("crm-2"));
        assert!(!is_name("Billd"));
        assert!(!is_name("2crm"));
        assert!(!is_name(""));
    }
}
