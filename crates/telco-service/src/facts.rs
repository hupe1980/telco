//! Facts and their events: one state change writes both in the caller's transaction, so
//! an event exists exactly when its fact does (the outbox the delivery worker reads).

use sqlx::PgConnection;
pub use telco_events::Payload;
use time::Date;
use uuid::Uuid;

/// One state change: the fact and its event.
pub struct Change<'a> {
    /// `contract/<id>`, `subscription/<id>`, `bill/<id>`, …
    pub subject: String,
    /// The fact kind, e.g. `contract-approved`.
    pub kind: &'static str,
    /// The event: its type and data, made only from a typed `telco_events` payload, so
    /// the data always matches its published schema.
    pub event: Payload,
    /// The clock date.
    pub business_date: Date,
    /// The date the change takes effect, if it differs.
    pub effective_on: Option<Date>,
    /// `api`, `inbox` or `pass:<name>`.
    pub actor: &'a str,
    /// A key that makes the change happen at most once.
    pub dedup: Option<String>,
}

/// Writes the fact and, if the fact was new, the event. Returns whether it was new.
pub async fn record(conn: &mut PgConnection, c: Change<'_>) -> Result<bool, sqlx::Error> {
    let inserted: Option<i64> = sqlx::query_scalar(
        "INSERT INTO facts (subject, kind, business_date, effective_on, data, actor, dedup_key)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (dedup_key) DO NOTHING
         RETURNING seq",
    )
    .bind(&c.subject)
    .bind(c.kind)
    .bind(c.business_date)
    .bind(c.effective_on)
    .bind(c.event.data())
    .bind(c.actor)
    .bind(&c.dedup)
    .fetch_optional(&mut *conn)
    .await?;
    if inserted.is_none() {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO events (id, type, subject, business_date, data) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(c.event.kind())
    .bind(&c.subject)
    .bind(c.business_date)
    .bind(c.event.data())
    .execute(&mut *conn)
    .await?;
    Ok(true)
}
