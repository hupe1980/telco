//! Private seal-month inventory for reconciliation with the delivery provider.
use super::{AppState, Params};
use axum::{
    extract::State,
    http::header,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use telco_core::Period;
use telco_service::problem::Problem;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    seal_month: Period,
}

pub(super) async fn snapshot(
    State(state): State<AppState>,
    Params(scope): Params<Scope>,
) -> Result<Response, Problem> {
    let month = scope.seal_month;
    let today = state.today();
    if month.last_day() >= today {
        return Err(Problem::invalid(
            "dispatch.month-open",
            "Der Ausstellungsmonat ist noch nicht abgeschlossen.",
        ));
    }
    // One statement captures the installation identity, proofs and excluded count together.
    let (estate, excluded, sqlx::types::Json(rows)): (Uuid, i64, sqlx::types::Json<Vec<Value>>) =
        sqlx::query_as(
            "WITH eligible AS (
                SELECT id, kind, sealed_on FROM bills
                WHERE sealed_on >= $1 AND sealed_on < $2 AND kind IN ('invoice', 'final')
                ORDER BY sealed_on, id LIMIT 10001
             )
             SELECT e.id,
                (SELECT count(*) FROM bills
                 WHERE sealed_on >= $1 AND sealed_on < $2 AND kind = 'credit-note'),
                COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'bill', b.id, 'sealed_on', b.sealed_on, 'kind', b.kind,
                        'proof', CASE WHEN d.bill IS NOT NULL THEN jsonb_build_object(
                            'dispatched_on', d.dispatched_on, 'reference', d.reference
                        ) END
                    ) ORDER BY b.id)
                    FROM eligible b LEFT JOIN invoice_dispatches d ON d.bill = b.id
                ), '[]'::jsonb)
             FROM billing_estate e WHERE singleton",
        )
        .bind(month.first_day())
        .bind(month.next().first_day())
        .fetch_one(&state.pool)
        .await?;
    let count = rows.len();
    if count > 10_000 {
        return Err(Problem::invalid(
            "dispatch.scope-limit",
            "Der Ausstellungsmonat umfasst mehr als 10.000 Rechnungen.",
        ));
    }
    let body = json!({
        "format": "telco.dispatch-snapshot.v1",
        "estate": estate,
        "seal_month": month,
        "from": month.first_day().to_string(),
        "until": month.next().first_day().to_string(),
        "captured_on": today.to_string(),
        "eligible_count": count,
        "excluded_credit_count": excluded,
        "invoices": rows,
    })
    .to_string();
    let etag = format!("\"{}\"", crate::billing::sha256_bytes(body.as_bytes()));
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::ETAG, &etag),
        ],
        body,
    )
        .into_response())
}
