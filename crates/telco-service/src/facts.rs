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

/// One event of a type outside the catalogue (see [`crate::feed::Declared`]): its
/// envelope's `subject` and `partitionkey` as its own contract says (`None` leaves one
/// out), and its data, which its `dataschema` describes.
#[derive(Debug, Clone)]
pub struct Emitted<'a> {
    /// The declared type.
    pub declared: &'a crate::feed::Declared,
    /// The envelope's `subject`.
    pub subject: Option<String>,
    /// The envelope's `partitionkey`.
    pub partitionkey: Option<String>,
    /// The document.
    pub data: &'a serde_json::Value,
    /// The clock date.
    pub business_date: Date,
}

/// Writes a declared type's event into the outbox, in the caller's transaction, and
/// returns its id. The feed and every delivery carry it with its own `dataschema`.
///
/// # Errors
/// The database's.
pub async fn emit(conn: &mut PgConnection, e: Emitted<'_>) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO events (id, type, subject, partitionkey, business_date, data, dataschema)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(e.declared.name)
    .bind(&e.subject)
    .bind(&e.partitionkey)
    .bind(e.business_date)
    .bind(e.data)
    .bind(e.declared.dataschema)
    .execute(conn)
    .await?;
    Ok(id)
}
