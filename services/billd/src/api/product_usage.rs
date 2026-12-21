//! Account-scoped TMF635 reads over accepted mobile measurements.
use axum::extract::State;
use axum::http::{StatusCode, header::CACHE_CONTROL};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rutmf::core::{Characteristic, Ref};
use rutmf::usage::{ProductUsage, ProductUsageStatus};
use serde::Deserialize;
use telco_service::auth::{Caller, Role};
use time::Date;
use uuid::Uuid;

use super::{AppState, Id, Params, Problem};

pub(super) const COLLECTION: &str = "/tmf-api/productUsageManagement/v5/productUsage";
pub(super) const ITEM: &str = "/tmf-api/productUsageManagement/v5/productUsage/{id}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListQuery {
    offset: Option<u32>,
    limit: Option<u16>,
    #[serde(rename = "product.id")]
    product: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct Measurement {
    id: Uuid,
    subscription_id: Uuid,
    kind: String,
    used_on: Date,
    unit: String,
    quantity: i64,
    bill_id: Option<Uuid>,
    prepaid_rated: bool,
}

macro_rules! measurements {
    ($filter:literal) => {
        concat!(
            "SELECT m.id, m.subscription_id, u.kind, u.used_on, m.unit, u.quantity, u.bill_id, u.prepaid_revision IS NOT NULL AS prepaid_rated
             FROM mobile_usage m
             JOIN usage u USING(subscription_id, usage_id)
             JOIN subscriptions s ON s.id = u.subscription_id
             JOIN contracts c ON c.id = s.contract_id
             WHERE m.status = 'accepted' AND ($1::uuid IS NULL OR c.billing_account_id = $1) ",
            $filter
        )
    };
}

/// The one account a usage reader may read, or every account.
fn scope(caller: &Caller) -> Result<Option<Uuid>, Problem> {
    match caller.role {
        Role::UsageReader(account) => Ok(Some(account)),
        Role::Operator | Role::Integration | Role::Read => Ok(None),
        _ => Err(Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Kein Zugriff auf diese Ressource.",
        )),
    }
}

impl Measurement {
    fn project(self) -> ProductUsage {
        let mut characteristics = vec![
            Characteristic::new("quantity", self.quantity.to_string()),
            Characteristic::new("unit", self.unit),
            Characteristic::new("usageDate", self.used_on.to_string()),
        ];
        if let Some(id) = self.bill_id {
            characteristics.push(Characteristic::new("customerBillId", id.to_string()));
        }
        ProductUsage::builder()
            .id(self.id.to_string())
            .href(format!("{COLLECTION}/{}", self.id))
            .product(Ref::new(self.subscription_id.to_string()))
            .usage_type(self.kind)
            .usage_characteristic(characteristics)
            .status(if self.bill_id.is_some() || self.prepaid_rated {
                ProductUsageStatus::Rated
            } else {
                ProductUsageStatus::Validated
            })
            .build()
    }
}

pub(super) async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Response, Problem> {
    let row = sqlx::query_as::<_, Measurement>(measurements!("AND m.id = $2"))
        .bind(scope(&c)?)
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| {
            Problem::new(
                StatusCode::NOT_FOUND,
                "not-found",
                "Nutzungsdatensatz nicht gefunden.",
            )
        })?;
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(row.project())).into_response())
}

pub(super) async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Params(q): Params<ListQuery>,
) -> Result<Response, Problem> {
    let limit = q.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return Err(Problem::invalid(
            "request.invalid",
            "Die Seitengröße muss zwischen 1 und 100 liegen.",
        ));
    }
    let mut rows = sqlx::query_as::<_, Measurement>(measurements!(
        "AND ($2::uuid IS NULL OR m.subscription_id = $2) ORDER BY m.id LIMIT $3 OFFSET $4"
    ))
    .bind(scope(&c)?)
    .bind(q.product)
    .bind(i64::from(limit) + 1)
    .bind(i64::from(q.offset.unwrap_or_default()))
    .fetch_all(&s.pool)
    .await?;
    let status = if rows.len() > usize::from(limit) {
        rows.pop();
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let count = rows.len().to_string();
    let page: Vec<_> = rows.into_iter().map(Measurement::project).collect();
    Ok((
        status,
        [
            (CACHE_CONTROL.as_str(), "private, no-store"),
            ("x-result-count", &count),
        ],
        Json(page),
    )
        .into_response())
}

/// The pricing decision retained at acceptance, even if a new mapping becomes effective later.
pub(super) async fn evidence(State(s): State<AppState>, Id(id): Id) -> Result<Response, Problem> {
    let row: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'id', m.id, 'source', m.source, 'record_id', m.record_id,
           'subscription_id', m.subscription_id, 'used_on', m.used_on,
           'rating_group', m.rating_group, 'unit', m.unit, 'quantity', m.quantity::text,
           'status', m.status, 'reason', m.reason, 'kind', m.kind,
           'zone', m.zone, 'policy_revision', m.revision, 'mapping_id', m.mapping_id,
           'book_version', m.book_version, 'book_hash', m.book_hash, 'plan', m.plan,
           'bill_id', u.bill_id, 'disposition', CASE WHEN d.usage IS NOT NULL THEN
              jsonb_build_object('evidence', d.evidence, 'outcome', d.outcome,
                  'actor', d.operator, 'decided_on', d.decided_on) END)
         FROM mobile_usage m LEFT JOIN usage u USING(subscription_id, usage_id)
         LEFT JOIN mobile_dispositions d ON d.usage = m.id
         WHERE m.id = $1",
    )
    .bind(id)
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| {
        Problem::new(
            StatusCode::NOT_FOUND,
            "not-found",
            "Nutzungsdatensatz nicht gefunden.",
        )
    })?;
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(row)).into_response())
}
