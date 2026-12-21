//! A service's event feed and its catalogue: the same `CloudEvents` envelopes a
//! subscriber receives by delivery, readable by cursor.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};
use telco_events::envelope::{Actor, CloudEvent, Correlation, Envelope, Required};
use time::Date;
use uuid::Uuid;

use crate::extract::PAGE_LIMIT;
use crate::filter::{Filters, Scope};
use crate::problem::Problem;

/// A filtered page reads at most this many stored events, so a narrow filter cannot
/// turn one request into a scan of the whole feed.
pub const SCAN: i64 = 1_000;

/// `GET /events` parameters.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedQuery {
    /// The cursor: events after this feed position (the previous page's `next`).
    #[serde(default)]
    pub after: i64,
    /// At most this many (1–500, default 100).
    pub limit: Option<i64>,
    /// A Subscriptions API filter list as JSON: `[{"prefix":{"type":"de.telco.bill."}}]`.
    pub filter: Option<String>,
    /// Comma-separated subjects, 1–50: `contract/…,bill/…`. Selected in the database, so
    /// the history of one object needs no walk through the feed; `filter` applies after.
    pub subjects: Option<String>,
}

/// The most subjects one request may name.
const MAX_SUBJECTS: usize = 50;

/// Reads a `subjects` parameter; `422 request.invalid` names it.
fn subjects(list: Option<&str>) -> Result<Option<Vec<String>>, Problem> {
    let Some(list) = list else { return Ok(None) };
    let subjects: Vec<String> = list.split(',').map(|s| s.trim().to_owned()).collect();
    if subjects.len() > MAX_SUBJECTS || subjects.iter().any(String::is_empty) {
        return Err(Problem::invalid(
            "request.invalid",
            format!("Der Parameter subjects nennt 1 bis {MAX_SUBJECTS} Bezugsobjekte, mit Komma getrennt."),
        )
        .fix("subjects z. B. als contract/…,bill/… angeben und längere Listen aufteilen."));
    }
    Ok(Some(subjects))
}

/// One page of the feed.
#[derive(Debug, Serialize)]
pub struct Feed {
    /// Oldest first.
    pub events: Vec<CloudEvent>,
    /// The cursor for the next page: the last position read, which with a filter may be
    /// past the last event shown.
    pub next: i64,
}

#[derive(FromRow)]
struct EventRow {
    seq: i64,
    id: Uuid,
    kind: String,
    subject: Option<String>,
    partitionkey: Option<String>,
    recorded_at: time::OffsetDateTime,
    business_date: Date,
    data: Value,
    orderref: Option<String>,
    dataschema: Option<String>,
    correlationid: Option<String>,
    causationid: Option<String>,
    authtype: Option<String>,
    authid: Option<String>,
}

fn decode(e: impl std::error::Error + Send + Sync + 'static) -> sqlx::Error {
    sqlx::Error::Decode(Box::new(e))
}

impl EventRow {
    /// The stored row as the envelope a subscriber receives: telco's own types through
    /// the catalogue, a declared type with its own schema, subject and partition key.
    fn envelope(self, source: &str) -> Result<CloudEvent, sqlx::Error> {
        let correlation = self
            .correlationid
            .as_deref()
            .map(|correlationid| Correlation {
                correlationid,
                causationid: self.causationid.as_deref().unwrap_or(correlationid),
            });
        let actor = match (self.authtype.as_deref(), self.authid.as_deref()) {
            (Some("service_account"), Some(n)) => Some(Actor::ServiceAccount(n)),
            (Some(_), Some(n)) => Some(Actor::ApiKey(n)),
            _ => None,
        };
        let id = self.id.to_string();
        let r = Required {
            source,
            id: &id,
            time: self.recorded_at,
            business_date: self.business_date,
            correlation,
            actor,
        };
        let mut e = if let Some(schema) = &self.dataschema {
            Envelope::declared(
                &self.kind,
                schema,
                &self.data,
                self.subject.as_deref(),
                self.partitionkey.as_deref(),
                r,
            )
        } else {
            let payload = telco_events::Payload::stored(&self.kind, self.data).map_err(decode)?;
            Envelope::new(&payload, self.subject.as_deref().unwrap_or_default(), r)
        };
        if let Some(reference) = &self.orderref {
            e = e.orderref(reference);
        }
        e.build().map_err(decode)
    }
}

/// Reads a `filter` parameter; `422 request.invalid` names it.
///
/// # Errors
/// The problem.
pub fn filters(filter: Option<&str>) -> Result<Filters, Problem> {
    filter.map_or_else(
        || Ok(Filters::default()),
        |f| {
            crate::filter::parse(f).map_err(|e| {
                Problem::invalid(
                    "request.invalid",
                    format!("Der Parameter filter ist ungültig: {e}."),
                )
                .fix("filter als URL-kodierte JSON-Liste angeben, z. B. [{\"prefix\":{\"type\":\"de.telco.bill.\"}}].")
            })
        },
    )
}

/// Every event after `after` on `conn`, oldest first, with its feed position (the
/// delivery worker's read).
pub async fn events_on(
    conn: &mut sqlx::PgConnection,
    source: &str,
    after: i64,
    limit: i64,
) -> Result<Vec<(i64, CloudEvent)>, sqlx::Error> {
    query(conn, source, after, None, limit).await
}

async fn query<'e>(
    ex: impl sqlx::PgExecutor<'e>,
    source: &str,
    after: i64,
    subjects: Option<&[String]>,
    limit: i64,
) -> Result<Vec<(i64, CloudEvent)>, sqlx::Error> {
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT seq, id, type AS kind, subject, partitionkey, recorded_at, business_date, data, orderref, dataschema,
                correlationid, causationid, authtype, authid FROM events
         WHERE seq > $1 AND ($3::text[] IS NULL OR subject = ANY($3)) ORDER BY seq LIMIT $2",
    )
    .bind(after)
    .bind(limit)
    .bind(subjects)
    .fetch_all(ex)
    .await?;
    rows.into_iter()
        .map(|r| {
            let seq = r.seq;
            r.envelope(source).map(|e| (seq, e))
        })
        .collect()
}

/// Events after `after` about `subjects` (all when `None`), within `scope` and matching
/// `filters`, at most `limit`, reading
/// at most [`SCAN`] stored events; with the last position read.
///
/// # Errors
/// The database's.
pub async fn select(
    pool: &PgPool,
    source: &str,
    after: i64,
    limit: i64,
    subjects: Option<&[String]>,
    scope: &Scope,
    filters: &Filters,
) -> Result<(Vec<CloudEvent>, i64), sqlx::Error> {
    let rows = query(pool, source, after, subjects, SCAN).await?;
    let mut next = after;
    let mut events = Vec::new();
    for (seq, e) in rows {
        if i64::try_from(events.len()).unwrap_or(i64::MAX) >= limit {
            break;
        }
        next = seq;
        if crate::filter::wants(scope, filters, &e) {
            events.push(e);
        }
    }
    Ok((events, next))
}

/// `GET /events`: one page of the events the caller may read.
///
/// # Errors
/// `422` for an invalid filter or subject list, `500` for the database.
pub async fn page(
    pool: &PgPool,
    source: &str,
    q: &FeedQuery,
    caller: &crate::auth::Caller,
) -> Result<Feed, Problem> {
    let limit = q.limit.unwrap_or(100).clamp(1, PAGE_LIMIT);
    let filters = filters(q.filter.as_deref())?;
    let subjects = subjects(q.subjects.as_deref())?;
    let (events, next) = select(
        pool,
        source,
        q.after.max(0),
        limit,
        subjects.as_deref(),
        &caller.scope,
        &filters,
    )
    .await?;
    Ok(Feed { events, next })
}

/// A type outside telco's catalogue that a daemon emits or consumes, declared by the
/// daemon: its name, the URI of its data's schema (the event's `dataschema`), one
/// sentence, and for a consumed type the route that takes it.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Declared {
    /// The `type` it is emitted under, or the document's name when it is consumed under
    /// any type.
    pub name: &'static str,
    /// The schema URI a consumer routes by.
    pub dataschema: &'static str,
    /// One sentence.
    pub meaning: &'static str,
    /// Where a sender posts it; empty for an emitted type.
    pub route: &'static str,
}

/// `GET /event-types`: what a service emits (its catalogue source's types, and the types
/// outside the catalogue it declares) and consumes: catalogue types within `consumes`
/// (full types or prefixes ending in `.`; none when empty),
/// and declared documents by `dataschema`.
pub fn catalogue(
    hub: &crate::webhooks::Hub,
    emits: &[Declared],
    consumes: &[&str],
    takes: &[Declared],
) -> Value {
    let source = hub.source.as_str();
    let inputs: Vec<&telco_events::Type> = telco_events::CATALOGUE
        .iter()
        .filter(|t| !consumes.is_empty() && Scope::of(consumes).allows(t.name))
        .collect();
    // Each type with its data's JSON Schema, as committed in `schemas/events/v1/`.
    let typed = |t: &telco_events::Type| {
        let from = if t.source == telco_events::sources::ANY {
            source.to_owned()
        } else {
            hub.source_of(t.source)
        };
        json!({
            "type": t.name,
            "source": from,
            "meaning": t.meaning,
            "dataschema": t.dataschema,
            "schema": telco_events::schema(t.name),
        })
    };
    json!({
        "source": source,
        "specversion": "1.0",
        "datacontenttype": "application/json",
        "emits": telco_events::emitted_by(hub.service)
            .map(typed)
            .chain(emits.iter().map(|r| {
                json!({
                    "type": r.name,
                    "source": source,
                    "meaning": r.meaning,
                    "dataschema": r.dataschema,
                })
            }))
            .collect::<Vec<_>>(),
        "consumes": inputs
            .into_iter()
            .map(typed)
            .chain(takes.iter().map(|p| {
                json!({
                    "name": p.name,
                    "dataschema": p.dataschema,
                    "meaning": p.meaning,
                    "route": p.route,
                })
            }))
            .collect::<Vec<_>>(),
    })
}
