//! The inbox: a delivery is verified before anything else happens, then taken once.
//!
//! Order of work for `POST /inbox`: the body limit (the router), the signature
//! ([`accept`]), then the receiver's own transaction, which [`claim`]s the event id with
//! its outcome. A redelivery finds the id and changes nothing.

use axum::http::{HeaderMap, StatusCode};
use sqlx::PgConnection;
use telco_events::CloudEvent;

use crate::problem::Problem;
use crate::webhook::{self, Secret};

/// The table every receiving service has.
pub const SQL: &str = r"
CREATE TABLE IF NOT EXISTS inbox (
    event_id    uuid PRIMARY KEY,
    type        text NOT NULL,
    source      text NOT NULL,
    subject     text NOT NULL,
    outcome     text NOT NULL CHECK (outcome IN ('applied', 'ignored', 'gone')),
    received_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
DROP TRIGGER IF EXISTS inbox_append_only ON inbox;
CREATE TRIGGER inbox_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON inbox
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
";

/// What happened to a delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Its effect was applied.
    Applied,
    /// Taken, but it means nothing to this service.
    Ignored,
    /// The resource it names no longer exists at the source.
    Gone,
    /// Taken before; nothing changed.
    Duplicate,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Ignored => "ignored",
            Self::Gone => "gone",
            Self::Duplicate => "duplicate",
        }
    }
}

/// Verifies a delivery and reads its envelope. Refusals: 401 `inbox.unauthenticated`
/// (naming which check failed, never a secret), 422 `request.invalid`.
pub fn accept(
    secrets: &[Secret],
    headers: &HeaderMap,
    body: &[u8],
    now_unix: i64,
) -> Result<CloudEvent, Problem> {
    let header = |h: &'static str| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let id = webhook::verify(secrets, header, body, now_unix).map_err(|r| {
        Problem::new(
            StatusCode::UNAUTHORIZED,
            "inbox.unauthenticated",
            r.to_string(),
        )
    })?;
    let event: CloudEvent = serde_json::from_slice(body).map_err(|_| {
        Problem::invalid(
            "request.invalid",
            "the delivery is not a CloudEvents 1.0 envelope",
        )
    })?;
    if event.specversion != "1.0" || event.id.to_string() != id {
        return Err(Problem::invalid(
            "request.invalid",
            "the envelope's specversion must be 1.0 and its id the webhook-id",
        ));
    }
    Ok(event)
}

/// Whether the event was taken before.
pub async fn seen(conn: &mut PgConnection, event: &CloudEvent) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM inbox WHERE event_id = $1)")
        .bind(event.id)
        .fetch_one(conn)
        .await
}

/// Takes the event with its outcome, in the caller's transaction. `false` when it was
/// taken before — the caller's effect must then not be applied.
pub async fn claim(
    conn: &mut PgConnection,
    event: &CloudEvent,
    outcome: Outcome,
) -> Result<bool, sqlx::Error> {
    let stored = if outcome == Outcome::Duplicate {
        Outcome::Ignored
    } else {
        outcome
    };
    let n = sqlx::query(
        "INSERT INTO inbox (event_id, type, source, subject, outcome) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (event_id) DO NOTHING",
    )
    .bind(event.id)
    .bind(&event.kind)
    .bind(&event.source)
    .bind(&event.subject)
    .bind(stored.as_str())
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n == 1)
}
