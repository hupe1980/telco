//! TMF678 list and retrieve profile over immutable invoices.
use axum::extract::State;
use axum::http::{StatusCode, header::CACHE_CONTROL};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rust_decimal::Decimal;
use rutmf::bill::CustomerBill;
use rutmf::core::{Money, Ref, TimePeriod, Timestamp};
use serde::Deserialize;
use sqlx::FromRow;
use telco_service::auth::{Caller, Role};
use time::Date;
use uuid::Uuid;

use super::{AppState, Id, Params, Problem};

pub(super) const COLLECTION: &str = "/tmf-api/customerBillManagement/v5/customerBill";
pub(super) const ITEM: &str = "/tmf-api/customerBillManagement/v5/customerBill/{id}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListQuery {
    offset: Option<u32>,
    limit: Option<u16>,
    #[serde(rename = "billingAccount.id")]
    account: Option<Uuid>,
}

#[derive(FromRow)]
struct Invoice {
    id: Uuid,
    billing_account_id: Uuid,
    number: String,
    kind: String,
    sealed_on: Date,
    net: Decimal,
    gross: Decimal,
    service_from: Option<Date>,
    service_to: Option<Date>,
}

// Read the dates captured in the seal, including credits. Avoid fetching recipient details.
macro_rules! select_invoices {
    ($predicate:literal) => {
        concat!(
            "SELECT id, billing_account_id, number, kind, sealed_on, net, gross,
    (content #>> '{document,service_from}')::date AS service_from,
    (content #>> '{document,service_to}')::date AS service_to
    FROM bills WHERE ($1::uuid IS NULL OR billing_account_id = $1) ",
            $predicate
        )
    };
}

#[derive(Clone, Copy)]
pub(super) enum Resource {
    Bill,
    Usage,
}

pub(super) fn scope(caller: &Caller, resource: Resource) -> Result<Option<Uuid>, Problem> {
    match (caller.role, resource) {
        (Role::BillReader(account), Resource::Bill)
        | (Role::UsageReader(account), Resource::Usage) => Ok(Some(account)),
        (Role::Operator | Role::Integration | Role::Read, _) => Ok(None),
        _ => Err(Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Kein Zugriff auf diese Ressource.",
        )),
    }
}

fn instant(day: Date, end: bool) -> Result<Timestamp, Problem> {
    let invalid = |_| {
        Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Ungültiges Rechnungsdatum.",
        )
    };
    let local = day
        .to_string()
        .parse::<jiff::civil::Date>()
        .map_err(invalid)?;
    let time = if end {
        local.at(23, 59, 59, 999_999_999)
    } else {
        local.at(0, 0, 0, 0)
    };
    Ok(time.in_tz("Europe/Berlin").map_err(invalid)?.into())
}

impl Invoice {
    fn project(self) -> Result<CustomerBill, Problem> {
        let mut bill = CustomerBill::builder()
            .id(self.id.to_string())
            .href(format!("{COLLECTION}/{}", self.id))
            .bill_no(self.number)
            .category(self.kind)
            .billing_account(Ref::new(self.billing_account_id.to_string()))
            .bill_date(instant(self.sealed_on, false)?)
            .tax_excluded_amount(Money::new("EUR", self.net))
            .tax_included_amount(Money::new("EUR", self.gross))
            .build();
        if self.service_from.is_some() || self.service_to.is_some() {
            let mut period = TimePeriod::default();
            period.start_date_time = self.service_from.map(|d| instant(d, false)).transpose()?;
            period.end_date_time = self.service_to.map(|d| instant(d, true)).transpose()?;
            bill.billing_period = Some(period);
        }
        Ok(bill)
    }
}

pub(super) async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Response, Problem> {
    let sql = select_invoices!("AND id = $2");
    let row: Invoice = sqlx::query_as(sql)
        .bind(scope(&c, Resource::Bill)?)
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| {
            Problem::new(
                StatusCode::NOT_FOUND,
                "not-found",
                "Unter dieser ID wurde keine Rechnung gefunden.",
            )
        })?;
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(row.project()?)).into_response())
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
    let sql = select_invoices!(
        "AND ($2::uuid IS NULL OR billing_account_id = $2)
        ORDER BY number LIMIT $3 OFFSET $4"
    );
    let mut rows: Vec<Invoice> = sqlx::query_as(sql)
        .bind(scope(&c, Resource::Bill)?)
        .bind(q.account)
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
    let bills = rows
        .into_iter()
        .map(Invoice::project)
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        status,
        [
            ("cache-control", "private, no-store".to_owned()),
            ("x-result-count", bills.len().to_string()),
        ],
        Json(bills),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_json_amount_survives_binary_float_precision_boundary() {
        for amount in ["9007199254740992.01", "-9007199254740992.01"] {
            let value = amount.parse::<Decimal>().unwrap();
            let invoice = Invoice {
                id: Uuid::nil(),
                billing_account_id: Uuid::nil(),
                number: "RE-1".into(),
                kind: "invoice".into(),
                sealed_on: Date::from_calendar_date(2026, time::Month::November, 1).unwrap(),
                net: value,
                gross: value,
                service_from: None,
                service_to: None,
            };
            let wire = serde_json::to_vec(&invoice.project().unwrap()).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&wire).unwrap();
            for field in ["taxIncludedAmount", "taxExcludedAmount"] {
                assert_eq!(json[field]["unit"], "EUR");
                assert_eq!(
                    json[field]["value"].as_number().unwrap().to_string(),
                    amount
                );
            }
            let bill: CustomerBill = serde_json::from_slice(&wire).unwrap();
            assert_eq!(bill.tax_included_amount.unwrap().value, Some(value));
            assert_eq!(bill.tax_excluded_amount.unwrap().value, Some(value));
        }
    }
}
