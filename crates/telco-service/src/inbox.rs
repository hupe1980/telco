//! The inbox: a delivery is verified before anything else happens, then taken once.
//!
//! Order of work for `POST /inbox`: the body limit (the router), the signature
//! ([`accept`]), then the receiver's own transaction, which [`claim`]s the event with its
//! outcome. An event is (sender, `source`, `id`): the sender is whoever's secret verified
//! the signature, because `source` is only what the sender claims. A redelivery finds the
//! event and changes nothing; the same `source` and `id` from another sender is a conflict.

use axum::http::{HeaderMap, StatusCode};
use sqlx::PgConnection;
use telco_events::CloudEvent;

use crate::problem::Problem;
use crate::webhook::{self, Secret};

/// The table every receiving service has.
pub const SQL: &str = r"
CREATE TABLE IF NOT EXISTS inbox (
    sender      text NOT NULL,
    source      text NOT NULL,
    id          text NOT NULL CHECK (length(id) BETWEEN 1 AND 256),
    type        text NOT NULL,
    subject     text,
    outcome     text NOT NULL CHECK (outcome IN ('applied', 'ignored', 'gone')),
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (sender, source, id)
);
CREATE INDEX IF NOT EXISTS inbox_event ON inbox (source, id);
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
/// (naming which check failed, never a secret), 422 `inbox.classification` (no
/// `dataclassification`, or one this reader does not know), 422 `request.invalid`.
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
    let not_cloudevent = || {
        Problem::invalid(
            "request.invalid",
            "the delivery is not a CloudEvents 1.0 envelope",
        )
    };
    let raw: serde_json::Value = serde_json::from_slice(body).map_err(|_| not_cloudevent())?;
    if raw
        .get("dataclassification")
        .and_then(|c| serde_json::from_value::<telco_events::Classification>(c.clone()).ok())
        .is_none()
    {
        return Err(Problem::invalid(
            "inbox.classification",
            "the event needs dataclassification: public, internal, confidential or restricted",
        ));
    }
    let event: CloudEvent = serde_json::from_value(raw).map_err(|_| not_cloudevent())?;
    if event.specversion != "1.0" || event.id != id || event.id.is_empty() || event.id.len() > 256 {
        return Err(Problem::invalid(
            "request.invalid",
            "the envelope's specversion must be 1.0 and its id the webhook-id, at most 256 characters",
        ));
    }
    Ok(event)
}

/// Whether `sender` delivered the event before. The same `source` and `id` taken from
/// another sender is 409 `inbox.conflict`: a sender cannot shadow another's event.
pub async fn seen(
    conn: &mut PgConnection,
    sender: &str,
    event: &CloudEvent,
) -> Result<bool, Problem> {
    let senders: Vec<String> =
        sqlx::query_scalar("SELECT sender FROM inbox WHERE source = $1 AND id = $2")
            .bind(&event.source)
            .bind(&event.id)
            .fetch_all(conn)
            .await?;
    if senders.iter().any(|s| s != sender) {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "inbox.conflict",
            "another sender delivered an event with this source and id",
        ));
    }
    Ok(!senders.is_empty())
}

/// Takes the event with its outcome, in the caller's transaction. `false` when it was
/// taken before — the caller's effect must then not be applied.
pub async fn claim(
    conn: &mut PgConnection,
    sender: &str,
    event: &CloudEvent,
    outcome: Outcome,
) -> Result<bool, sqlx::Error> {
    let stored = if outcome == Outcome::Duplicate {
        Outcome::Ignored
    } else {
        outcome
    };
    let n = sqlx::query(
        "INSERT INTO inbox (sender, source, id, type, subject, outcome) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (sender, source, id) DO NOTHING",
    )
    .bind(sender)
    .bind(&event.source)
    .bind(&event.id)
    .bind(&event.kind)
    .bind(&event.subject)
    .bind(stored.as_str())
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n == 1)
}
