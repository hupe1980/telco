//! A service's event feed and its catalogue: the same `CloudEvents` envelopes a
//! subscriber receives by delivery, readable by cursor.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};
use telco_events::{CloudEvent, envelope, is_pattern};
use time::Date;
use uuid::Uuid;

use crate::extract::PAGE_LIMIT;
use crate::problem::Problem;

/// `GET /events` parameters.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedQuery {
    /// The cursor: events after this feed position (the previous page's `next`).
    #[serde(default)]
    pub after: i64,
    /// At most this many (1–500, default 100).
    pub limit: Option<i64>,
    /// Comma-separated type patterns: `de.telco.bill.*,de.telco.contract.ended`.
    pub types: Option<String>,
    /// Comma-separated subjects, at most 50: `contract/…,billing-account/…`.
    pub subjects: Option<String>,
}

/// One page of the feed.
#[derive(Debug, Serialize)]
pub struct Feed {
    /// Oldest first.
    pub events: Vec<CloudEvent>,
    /// The cursor for the next page.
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

/// Splits and checks a `types` parameter.
pub fn patterns(types: Option<&str>) -> Result<Vec<String>, Problem> {
    let types: Vec<String> = types
        .map(|t| {
            t.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(bad) = types.iter().find(|p| !is_pattern(p)) {
        return Err(Problem::invalid(
            "request.invalid",
            format!("`{bad}` is not a type pattern such as de.telco.bill.*"),
        ));
    }
    Ok(types)
}

/// Events after `after`, oldest first, as envelopes from `source`; with `types`, only
/// those matching one of the patterns (`*` is any run of characters).
pub async fn events(
    pool: &PgPool,
    source: &str,
    after: i64,
    limit: i64,
    types: &[String],
) -> Result<Vec<CloudEvent>, sqlx::Error> {
    let rows = query(pool, source, after, limit, types, &[], &[]).await?;
    Ok(rows.into_iter().map(|(_, e)| e).collect())
}

/// Every event after `after` on `conn`, oldest first (the delivery worker's read).
pub async fn events_on(
    conn: &mut sqlx::PgConnection,
    source: &str,
    after: i64,
    limit: i64,
) -> Result<Vec<(i64, CloudEvent)>, sqlx::Error> {
    query(conn, source, after, limit, &[], &[], &[]).await
}

async fn query<'e>(
    ex: impl sqlx::PgExecutor<'e>,
    source: &str,
    after: i64,
    limit: i64,
    types: &[String],
    subjects: &[String],
    scope: &[String],
) -> Result<Vec<(i64, CloudEvent)>, sqlx::Error> {
    // Patterns hold only [a-z0-9.*-] (checked by `patterns` and the key's config), so
    // `*` → `%` is exact.
    let like: Vec<String> = types.iter().map(|t| t.replace('*', "%")).collect();
    let scope: Vec<String> = scope.iter().map(|t| t.replace('*', "%")).collect();
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT seq, id, type AS kind, subject, partitionkey, recorded_at, business_date, data, orderref, dataschema,
                correlationid, causationid, authtype, authid FROM events
         WHERE seq > $1 AND (cardinality($3::text[]) = 0 OR type LIKE ANY($3))
           AND (cardinality($4::text[]) = 0 OR subject = ANY($4))
           AND (cardinality($5::text[]) = 0 OR type LIKE ANY($5))
         ORDER BY seq LIMIT $2",
    )
    .bind(after)
    .bind(limit)
    .bind(&like)
    .bind(subjects)
    .bind(&scope)
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let mut e = envelope(
                source,
                r.id,
                r.kind,
                r.subject.clone().unwrap_or_default(),
                r.recorded_at,
                r.business_date,
                r.data,
            );
            e.orderref = r.orderref;
            e.correlationid = r.correlationid;
            e.causationid = r.causationid;
            e.authtype = r.authtype;
            e.authid = r.authid;
            // A role contract's row says its subject and partition key itself, each
            // absent when the profile sets none.
            if let Some(profile) = r.dataschema {
                e.dataschema = profile;
                e.subject = r.subject;
                e.partitionkey = r.partitionkey;
            }
            (r.seq, e)
        })
        .collect())
}

/// `GET /events`: one page, of the types the caller may see.
pub async fn page(
    pool: &PgPool,
    source: &str,
    q: &FeedQuery,
    caller: &crate::auth::Caller,
) -> Result<Feed, Problem> {
    let limit = q.limit.unwrap_or(100).clamp(1, PAGE_LIMIT);
    let types = patterns(q.types.as_deref())?;
    let after = q.after.max(0);
    let subjects: Vec<String> = q
        .subjects
        .as_deref()
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if subjects.len() > 50 || subjects.iter().any(|s| s.len() > 80) {
        return Err(Problem::invalid(
            "request.invalid",
            "subjects: at most 50, each like contract/<id>",
        ));
    }
    let events = query(
        pool,
        source,
        after,
        limit,
        &types,
        &subjects,
        &caller.patterns,
    )
    .await?;
    let next = events.last().map_or(after, |(position, _)| *position);
    Ok(Feed {
        events: events.into_iter().map(|(_, e)| e).collect(),
        next,
    })
}

/// A shared data profile a service consumes under any event type, routed by its
/// `dataschema` (an open-utility-stack contract URN).
#[derive(Debug, Clone, Copy)]
pub struct Profile {
    /// The profile's name and version, `appointment@1`.
    pub name: &'static str,
    /// The URN a sender puts in `dataschema`.
    pub dataschema: &'static str,
    /// What the service does with it.
    pub meaning: &'static str,
    /// Where to send it.
    pub route: &'static str,
}

/// `GET /event-types`: what a service emits (by its catalogue source, and the role contracts in
/// `roles`, each with its profile's URN as `dataschema`) and consumes: its own
/// catalogue's types by pattern, and shared profiles by `dataschema`.
pub fn catalogue(
    hub: &crate::webhooks::Hub,
    roles: &[crate::roles::Role],
    consumes: &[&str],
    profiles: &[Profile],
) -> Value {
    let source = hub.source.as_str();
    let inputs: Vec<&telco_events::Type> = telco_events::CATALOGUE
        .iter()
        .filter(|t| consumes.iter().any(|p| telco_events::matches(p, t.name)))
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
            "dataschema": telco_events::dataschema(t.name),
            "schema": telco_events::schema(t.name),
        })
    };
    json!({
        "source": source,
        "specversion": "1.0",
        "datacontenttype": "application/json",
        "emits": telco_events::emitted_by(hub.service)
            .map(typed)
            .chain(roles.iter().map(|r| {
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
            .chain(profiles.iter().map(|p| {
                json!({
                    "profile": p.name,
                    "dataschema": p.dataschema,
                    "meaning": p.meaning,
                    "route": p.route,
                })
            }))
            .collect::<Vec<_>>(),
    })
}
