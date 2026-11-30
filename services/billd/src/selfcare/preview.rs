//! Compare the assigned line with a dated replacement, preserving its activation and earlier plan slices.
use super::{account, invalid, missing};
use crate::AppState;
use axum::{Extension, Json, extract::State};
use serde::Deserialize;
use serde_json::{Value, json};
use telco_core::{
    Period,
    bill::{BillInput, PlanSlice, SubscriptionInput, compose},
    quote::PlanRef,
};
use telco_service::{auth::Caller, extract::Params, problem::Problem};
use time::Date;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    subscription: Uuid,
    plan: String,
    #[serde(with = "telco_core::period::date_str")]
    from: Date,
}

pub(super) async fn quote(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Params(q): Params<Query>,
) -> Result<Json<Value>, Problem> {
    if q.from < s.today() {
        return Err(invalid());
    }
    let (start,end):(Date,Option<Date>)=sqlx::query_as("SELECT s.active_from,LEAST(s.ends_on,c.termination_effective_on-1)
        FROM subscriptions s JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 AND c.billing_account_id=$2
        AND c.state='effective' AND s.state='active' AND s.active_from<=$3
        AND (s.ends_on IS NULL OR s.ends_on>=$3) AND (c.termination_effective_on IS NULL OR c.termination_effective_on>$3)")
        .bind(q.subscription).bind(account(&c)?).bind(q.from).fetch_optional(&s.pool).await?.ok_or_else(missing)?;
    let slices:Vec<(String,String,Date,Option<Date>)>=sqlx::query_as("SELECT plan,book_version,lower(valid),upper(valid) FROM plan_slices WHERE subscription_id=$1 ORDER BY lower(valid)")
        .bind(q.subscription).fetch_all(&s.pool).await?;
    let slices: Vec<_> = slices
        .into_iter()
        .map(|(plan, book_version, from, to)| PlanSlice {
            plan,
            book_version,
            from,
            to,
        })
        .collect();
    let current = SubscriptionInput {
        id: q.subscription.to_string(),
        active_from: Some(start),
        ends_on: end,
        slices,
    };
    let mut proposed = current.clone();
    let pos = proposed
        .slices
        .iter()
        .position(|p| p.from <= q.from && p.to.is_none_or(|to| q.from < to))
        .ok_or_else(invalid)?;
    let old = proposed.slices[pos].clone();
    let target: PlanRef = q.plan.parse()?;
    if old.book_version != target.book_reference() {
        return Err(invalid());
    }
    let replacement = PlanSlice {
        from: q.from,
        to: old.to,
        plan: target.plan,
        book_version: old.book_version.clone(),
    };
    if q.from == old.from {
        proposed.slices[pos] = replacement;
    } else {
        proposed.slices[pos].to = Some(q.from);
        proposed.slices.insert(pos + 1, replacement);
    }
    let period = Period::containing(q.from);
    let existing = format!("{}/{}", old.book_version, old.plan);
    Ok(Json(
        json!({"from":q.from.to_string(),"currency":"EUR","current":simulate(&s,&current,period,&existing)?,
        "proposed":simulate(&s,&proposed,period,&q.plan)?,"assumption":"Vergleich für diesen Anschluss ohne zusätzliche Nutzung. Aktivierung und bereits vereinbarte Folgetarife bleiben berücksichtigt."}),
    ))
}

fn simulate(
    s: &AppState,
    sub: &SubscriptionInput,
    month: Period,
    reference: &str,
) -> Result<Value, Problem> {
    let lookup = |r: &str| s.books.get(r);
    let mut previous = Vec::new();
    let mut months = Vec::new();
    for period in [month.previous(), month, month.next()] {
        let rated = compose(
            &lookup,
            &BillInput {
                period,
                subscriptions: std::slice::from_ref(sub),
                usage: &[],
                billed_previous: &previous,
            },
        )?;
        if period >= month {
            months.push(json!(rated.totals));
        }
        previous = rated
            .charges
            .into_iter()
            .filter(|c| c.month == period)
            .collect();
    }
    Ok(
        json!({"reference":reference,"prices":months[0]["prices"],"first":months[0]["gross"],"regular":months[1]["gross"],"first_lines":months[0]["lines"],"following_lines":months[1]["lines"]}),
    )
}
