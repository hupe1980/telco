//! Why a sealed bill's lines cost what they cost, and why the bill changed: rules only.
//!
//! Both routes recompose the retained rating facts with the loaded books
//! (`telco_core::explain`). Recomposition is bounded per instance, so repeated reads of
//! large bills cannot crowd out billing.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::{Json, http::HeaderValue};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use telco_core::explain::{Briefing, Explanation, cause, explain};
use telco_core::replay::RatingFacts;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{AppState, Id};
use crate::problem::Problem;

/// Concurrent explanations per instance; each recomposes one or two bills.
static EXPLAINING: Semaphore = Semaphore::const_new(8);

const PRIVATE: (header::HeaderName, HeaderValue) = (
    header::CACHE_CONTROL,
    HeaderValue::from_static("private, no-store"),
);

fn busy() -> Problem {
    Problem::new(
        StatusCode::TOO_MANY_REQUESTS,
        "explanation.busy",
        "Gerade werden viele Rechnungen erklärt. Bitte gleich erneut versuchen.",
    )
}

/// Explains one bill from its sealed content and retained facts; `None` if unknown.
async fn explained(s: &AppState, id: Uuid) -> Result<Option<Explanation>, Problem> {
    let row: Option<(String, Value, Option<Value>)> = sqlx::query_as(
        "SELECT b.number,
                jsonb_build_object('charges', b.content->'charges', 'totals', b.content->'totals'),
                r.facts
         FROM bills b LEFT JOIN available_bill_replays r ON r.bill_id = b.id
         WHERE b.id = $1",
    )
    .bind(id)
    .fetch_optional(&s.pool)
    .await?;
    let Some((number, sealed, facts)) = row else {
        return Ok(None);
    };
    // Facts that no longer parse cannot be recomputed: the explainer then says so.
    let facts: Option<RatingFacts> = facts.and_then(|f| serde_json::from_value(f).ok());
    let books = |reference: &str| s.books.get(reference);
    Ok(Some(explain(&number, &sealed, facts.as_ref(), &books)))
}

/// `GET /bills/{id}/explanation`: every line with its verdict, claims and citations.
pub async fn explanation(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<impl IntoResponse, Problem> {
    let _slot = EXPLAINING.try_acquire().map_err(|_| busy())?;
    let explanation = explained(&s, id)
        .await?
        .ok_or_else(|| Problem::not_found("Rechnung"))?;
    Ok(([PRIVATE], Json(explanation)))
}

/// `GET /bills/{id}/comparison`: the change against the previous month, each changed
/// position with the cause the rules can prove.
pub async fn comparison(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<impl IntoResponse, Problem> {
    let _slot = EXPLAINING.try_acquire().map_err(|_| busy())?;
    let mut evidence: Value = sqlx::query_scalar(include_str!("comparison.sql"))
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| Problem::not_found("Rechnung"))?;
    if !evidence["refusal"].is_null() {
        return Ok(([PRIVATE], Json(evidence)));
    }
    if verify(&evidence).is_none() {
        // The sealed totals and positions disagree: never explain such a pair.
        evidence["refusal"] = json!("totals");
        evidence["changes"] = json!([]);
        return Ok(([PRIVATE], Json(evidence)));
    }
    let previous = evidence["previous"]
        .as_str()
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(|| Problem::not_found("Vormonatsrechnung"))?;
    let (Some(before), Some(after)) = (explained(&s, previous).await?, explained(&s, id).await?)
    else {
        return Err(Problem::not_found("Rechnung"));
    };
    let pick = |e: &'_ Explanation, lines: &Value| -> Vec<Briefing> {
        lines
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .filter_map(|n| {
                e.lines
                    .get(usize::try_from(n).ok()?.checked_sub(1)?)
                    .cloned()
            })
            .collect()
    };
    for change in evidence["changes"].as_array_mut().into_iter().flatten() {
        let old = pick(&before, &change["old_lines"]);
        let new = pick(&after, &change["new_lines"]);
        let found = cause(
            &old.iter().collect::<Vec<_>>(),
            &new.iter().collect::<Vec<_>>(),
        );
        change["cause"] = json!(found);
        change["why"] = json!(found.german());
    }
    Ok(([PRIVATE], Json(evidence)))
}

fn cents(value: &Value) -> Option<i128> {
    let n = Decimal::from_str_exact(value.as_str()?).ok()?.normalize();
    let shift = 2_u32.checked_sub(n.scale())?;
    n.mantissa().checked_mul(10_i128.pow(shift))
}

/// Checks the shown arithmetic: positions add up to the position delta, which with the
/// additional VAT of a net book is the gross difference.
fn verify(evidence: &Value) -> Option<()> {
    let totals = &evidence["reconciliation"];
    let movement = evidence["changes"]
        .as_array()?
        .iter()
        .try_fold(0_i128, |sum, row| {
            let delta = cents(&row["after"])?.checked_sub(cents(&row["before"])?)?;
            (delta == cents(&row["delta"])? && delta != 0).then_some(())?;
            sum.checked_add(delta)
        })?;
    let tax = match (
        evidence["prices"].as_str()?,
        totals.get("additional_vat_delta")?,
    ) {
        ("gross", Value::Null) => 0,
        ("net", value) => cents(value)?,
        _ => return None,
    };
    let difference =
        cents(&totals["current_gross"])?.checked_sub(cents(&totals["previous_gross"])?)?;
    (movement == cents(&totals["position_delta"])?
        && movement.checked_add(tax)? == difference
        && difference == cents(&evidence["gross_delta"])?)
    .then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> Value {
        json!({"prices":"gross","gross_delta":"30.00","refusal":null,
            "reconciliation":{"previous_gross":"29.97","current_gross":"59.97","position_delta":"30.00","additional_vat_delta":null},
            "changes":[{"before":"-30.00","after":"0.00","delta":"30.00"}]})
    }

    #[test]
    fn shown_arithmetic_must_add_up() {
        assert!(verify(&pair()).is_some());
        let mut off = pair();
        off["reconciliation"]["current_gross"] = json!("59.98");
        assert!(verify(&off).is_none());
        let mut vat = pair();
        vat["reconciliation"]["additional_vat_delta"] = json!("1.00");
        assert!(verify(&vat).is_none());
    }
}
