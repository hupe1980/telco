//! Measured usage and its current invoice assignment, grouped by month of use.
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use telco_core::period::{Period, date_str};
use time::Date;
use uuid::Uuid;

use super::{AppState, Id, Params};
use crate::problem::Problem;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    period: Option<Period>,
    after: Option<String>,
    limit: Option<u8>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Record {
    id: String,
    kind: String,
    #[serde(with = "date_str")]
    used_on: Date,
    #[serde(with = "date_str")]
    received_on: Date,
    quantity: String,
    bill_id: Option<Uuid>,
    prepaid_revision: Option<i64>,
    online_report: Option<Uuid>,
}

#[derive(Serialize)]
pub(super) struct Page {
    period: Period,
    records: Vec<Record>,
    next: Option<String>,
}

pub(super) async fn list(
    State(s): State<AppState>,
    Id(id): Id,
    Params(q): Params<Query>,
) -> Result<Json<Page>, Problem> {
    let period = q.period.unwrap_or_else(|| Period::containing(s.today()));
    let limit = q.limit.unwrap_or(50);
    if !(1..=100).contains(&limit)
        || q.after
            .as_ref()
            .is_some_and(|id| !(1..=128).contains(&id.chars().count()) || id.contains('\0'))
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Seitengröße oder Startkennung ungültig.",
        ));
    }
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM subscriptions WHERE id = $1)")
        .bind(id)
        .fetch_one(&s.pool)
        .await?
    {
        return Err(Problem::new(
            axum::http::StatusCode::NOT_FOUND,
            "not-found",
            "Anschluss nicht gefunden.",
        ));
    }
    let mut records = sqlx::query_as::<_, Record>(
        "SELECT usage_id AS id, kind, used_on, received_on, quantity::text AS quantity, bill_id, prepaid_revision, online_report
         FROM usage WHERE subscription_id = $1 AND date_trunc('month', used_on::timestamp)::date = $2
         AND usage_id > $3 ORDER BY usage_id LIMIT $4",
    )
    .bind(id)
    .bind(period.first_day())
    .bind(q.after.unwrap_or_default())
    .bind(i64::from(limit) + 1)
    .fetch_all(&s.pool)
    .await?;
    let next = if records.len() > usize::from(limit) {
        records.pop();
        records.last().map(|r| r.id.clone())
    } else {
        None
    };
    Ok(Json(Page {
        period,
        records,
        next,
    }))
}
