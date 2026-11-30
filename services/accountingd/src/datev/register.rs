//! Issued batches for one fiscal client, newest issue first.
use crate::{App, datev_format};
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
};
use doubleentry::prelude::LedgerId;
use serde::{Deserialize, Serialize};
use telco_core::Period;
use telco_service::problem::Problem;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    month: Period,
    journal: String,
    adviser: String,
    client: String,
    limit: Option<u16>,
    cursor: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
pub(super) struct Batch {
    id: Uuid,
    issued_on: String,
    profile_revision: String,
    entries: i32,
    rows: i32,
    parts: i32,
}

#[derive(Serialize)]
pub(super) struct Page {
    month: Period,
    journal: String,
    adviser: String,
    client: String,
    items: Vec<Batch>,
    next: Option<Uuid>,
}

fn invalid_selection() -> Problem {
    Problem::invalid(
        "datev.selection",
        "Buchungsmonat, Journal, Berater- und Mandantennummer sowie Seitengröße (1 bis 100) prüfen.",
    )
}

fn invalid_cursor() -> Problem {
    Problem::invalid(
        "datev.cursor",
        "Seitenmarke aus der vorherigen Antwort mit derselben Auswahl verwenden.",
    )
}

pub(super) async fn list(
    State(s): State<App>,
    query: Result<Query<Selection>, QueryRejection>,
) -> Result<Json<Page>, Problem> {
    let Query(q) = query.map_err(|_| invalid_selection())?;
    let journal = LedgerId::new(q.journal).map_err(|_| invalid_selection())?;
    let day = q.month.first_day();
    let limit = q.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) || !datev_format::valid_client(&q.adviser, &q.client) {
        return Err(invalid_selection());
    }

    // Immutable rows and serialized issuance let each continuation use a fresh transaction.
    // Resolving the opaque marker inside the scope also rejects a cursor from another client.
    let ceiling = if let Some(cursor) = q.cursor {
        let id = Uuid::try_parse(&cursor).map_err(|_| invalid_cursor())?;
        let anchor: i64 = sqlx::query_scalar(
            "SELECT issue_seq FROM finance_batches
             WHERE id=$1 AND ledger_id=$2 AND adviser=$3 AND client=$4 AND month=$5",
        )
        .bind(id)
        .bind(journal.as_str())
        .bind(&q.adviser)
        .bind(&q.client)
        .bind(day)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(invalid_cursor)?;
        anchor - 1
    } else {
        i64::MAX
    };
    let mut items: Vec<Batch> = sqlx::query_as(
        "SELECT id, issued_on, profile_revision, entry_count AS entries,
                row_count AS rows, part_count AS parts
         FROM finance_batches
         WHERE ledger_id=$1 AND adviser=$2 AND client=$3 AND month=$4 AND issue_seq <= $5
         ORDER BY issue_seq DESC LIMIT $6",
    )
    .bind(journal.as_str())
    .bind(&q.adviser)
    .bind(&q.client)
    .bind(day)
    .bind(ceiling)
    .bind(i64::from(limit) + 1)
    .fetch_all(&s.pool)
    .await?;
    let next = if items.len() > usize::from(limit) {
        items.pop();
        items.last().map(|item| item.id)
    } else {
        None
    };
    Ok(Json(Page {
        month: q.month,
        journal: journal.as_str().to_owned(),
        adviser: q.adviser,
        client: q.client,
        items,
        next,
    }))
}
