//! Attach authorised presentation data to frozen per-call billing evidence at read time.
use super::{parse_date, protection, upstream};
use crate::App;
use axum::{
    Extension, Json,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use mediation::RetentionPolicy;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use telco_render::pdf::{ItemisedCall, itemisation};
use telco_service::{
    auth::{Caller, Role},
    extract::{Id, Params},
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

#[derive(Deserialize)]
struct Invoice {
    id: Uuid,
    number: String,
    account: Uuid,
    prices: String,
    period: String,
    dispatched_on: Option<String>,
    records: Vec<Record>,
}
#[derive(Deserialize)]
struct Record {
    id: String,
    subscription: Uuid,
    amount: String,
    billed_units: u64,
    lines: Vec<usize>,
    open_objection_on: Option<String>,
}
#[derive(Deserialize)]
struct Lookup {
    expired: Vec<String>,
    invoices: Vec<Invoice>,
}

fn missing() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "not-found",
        "Kein Einzelverbindungsnachweis verfügbar.",
    )
}

fn expired(dispatch: Option<&str>, objection: Option<&str>, today: Date) -> Result<bool, Problem> {
    let Some(sent) = dispatch else {
        return Ok(false);
    };
    let sent = parse_date(sent)?.midnight().assume_utc();
    let policy = RetentionPolicy::billing_tdddg10(sent).ok_or_else(upstream)?;
    let deadline = policy.deadline().ok_or_else(upstream)?.date();
    let held = objection
        .map(parse_date)
        .transpose()?
        .is_some_and(|opened| opened <= deadline);
    // Dispatch is a date. The six-month period ends at the end of its last day (§ 188 BGB).
    Ok(today > deadline && !held)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Json,
    Pdf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    #[serde(default)]
    format: Format,
}

async fn facts_json<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    maximum: usize,
) -> Result<T, Problem> {
    if response.status() != StatusCode::OK {
        return Err(upstream());
    }
    let bytes = axum::body::to_bytes(
        axum::body::Body::new(reqwest::Body::from(response)),
        maximum,
    )
    .await
    .map_err(|_| upstream())?;
    serde_json::from_slice(&bytes).map_err(|_| upstream())
}

#[derive(Deserialize)]
struct BillingPurge {
    deleted: u64,
}

async fn invoice(app: &App, bill: Uuid) -> Result<Invoice, Problem> {
    let response = app
        .client
        .get(format!(
            "{}/voice-invoice-facts/{bill}",
            app.billd_url.trim_end_matches('/')
        ))
        .bearer_auth(&app.token)
        .send()
        .await
        .map_err(|_| upstream())?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(missing());
    }
    let facts: Invoice = facts_json(response, 8 * 1024 * 1024).await?;
    if facts.id != bill || !matches!(facts.prices.as_str(), "gross" | "net") {
        return Err(upstream());
    }
    Ok(facts)
}

pub(super) async fn read(
    State(app): State<App>,
    Extension(caller): Extension<Caller>,
    Id(id): Id,
    Params(query): Params<Options>,
) -> Result<Response, Problem> {
    let Role::Customer(account) = caller.role else {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Nur für das zugehörige Kundenkonto verfügbar.",
        ));
    };
    let facts = invoice(&app, id).await?;
    if facts.account != account {
        return Err(missing());
    }
    let keys: Vec<_> = facts.records.iter().map(|r| r.id.as_str()).collect();
    let stored: Vec<(String,Uuid,String,String,i64,bool)> = sqlx::query_as("SELECT meter,subscription,answered_at,destination,seconds,include_bundled FROM evn_calls WHERE accepted AND meter=ANY($1)")
        .bind(&keys).fetch_all(&app.pool).await?;
    if stored.is_empty() {
        return Err(missing());
    }
    let rated: BTreeMap<_, _> = facts.records.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut calls = Vec::new();
    for (key, subscription, answered_at, destination, seconds, bundled) in stored {
        let Some(r) = rated.get(key.as_str()) else {
            continue;
        };
        if r.subscription == subscription
            && (r.billed_units != 0 || bundled)
            && !expired(
                facts.dispatched_on.as_deref(),
                r.open_objection_on.as_deref(),
                app.today(),
            )?
            && protection(&app)?.safe_to_show(&destination)
        {
            calls.push(ItemisedCall {
                answered_at,
                destination,
                seconds,
                billed_units: r.billed_units,
                amount: r.amount.clone(),
                lines: r.lines.clone(),
            });
        }
    }
    if calls.is_empty() {
        return Err(missing());
    }
    calls.sort_by(|a, b| {
        (
            &a.answered_at,
            &a.destination,
            a.seconds,
            &a.amount,
            &a.lines,
        )
            .cmp(&(
                &b.answered_at,
                &b.destination,
                b.seconds,
                &b.amount,
                &b.lines,
            ))
    });
    let mut response = match query.format {
        Format::Json => Json(serde_json::json!({"bill":id,"number":facts.number,"prices":facts.prices,"calls":calls})).into_response(),
        Format::Pdf => {
            let date = parse_date(&facts.period)?;
            let bytes = tokio::task::spawn_blocking(move || itemisation(&facts.number,date,&facts.prices,&calls))
                .await.map_err(|_| upstream())?.map_err(|_| Problem::new(StatusCode::INTERNAL_SERVER_ERROR,"evn.render","Der Einzelverbindungsnachweis konnte nicht erzeugt werden."))?;
            ([(header::CONTENT_TYPE,"application/pdf"), (header::CONTENT_DISPOSITION,"attachment; filename=\"einzelverbindungsnachweis.pdf\"")],bytes).into_response()
        }
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

#[derive(Default, Serialize)]
pub(super) struct Sweep {
    deleted: u64,
    classified_deleted: u64,
    awaiting_dispatch: usize,
    awaiting_invoice: usize,
}

async fn sweep(app: &App) -> Result<Sweep, Problem> {
    let mut cursor = String::new();
    let response = app
        .client
        .post(format!(
            "{}/voice-invoice-facts/purge",
            app.billd_url.trim_end_matches('/')
        ))
        .bearer_auth(&app.token)
        .send()
        .await
        .map_err(|_| upstream())?;
    let owner: BillingPurge = facts_json(response, 1024).await?;
    let mut result = Sweep {
        classified_deleted: owner.deleted,
        ..Sweep::default()
    };
    let today = app.today();
    loop {
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT meter FROM evn_calls WHERE meter > $1 ORDER BY meter LIMIT 250",
        )
        .bind(&cursor)
        .fetch_all(&app.pool)
        .await?;
        let Some(last) = keys.last() else {
            break;
        };
        cursor.clone_from(last);
        let response = app
            .client
            .post(format!(
                "{}/voice-invoice-facts/lookup",
                app.billd_url.trim_end_matches('/')
            ))
            .bearer_auth(&app.token)
            .json(&serde_json::json!({"ids":keys}))
            .send()
            .await
            .map_err(|_| upstream())?;
        let lookup: Lookup = facts_json(response, 1024 * 1024).await?;
        let mut matched = std::collections::BTreeSet::new();
        let mut meters = Vec::new();
        let mut subscriptions = Vec::new();
        let mut unconditional = Vec::new();
        for key in &lookup.expired {
            if keys.binary_search(key).is_err() || !matched.insert(key.clone()) {
                return Err(upstream());
            }
        }
        for bill in lookup.invoices {
            for record in bill.records {
                if keys.binary_search(&record.id).is_err() || !matched.insert(record.id.clone()) {
                    return Err(upstream());
                }
                result.awaiting_dispatch += usize::from(bill.dispatched_on.is_none());
                let past_window = expired(
                    bill.dispatched_on.as_deref(),
                    record.open_objection_on.as_deref(),
                    today,
                )?;
                if past_window || record.billed_units == 0 {
                    meters.push(record.id);
                    subscriptions.push(record.subscription);
                    unconditional.push(past_window);
                }
            }
        }
        result.awaiting_invoice += keys.len() - matched.len();
        if meters.is_empty() && lookup.expired.is_empty() {
            continue;
        }
        let mut tx = telco_service::provenance::begin(&app.pool).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('usaged.evn.erasure',0))")
            .execute(&mut *tx)
            .await?;
        let removed:i64 = sqlx::query_scalar("WITH gone AS (
                DELETE FROM evn_calls c WHERE meter=ANY($4)
                OR EXISTS(SELECT FROM unnest($1::text[],$2::uuid[],$3::boolean[]) AS r(meter,subscription,expired)
                          WHERE c.meter=r.meter AND c.subscription=r.subscription AND (r.expired OR NOT c.include_bundled))
                RETURNING meter
            ), marked AS (INSERT INTO evn_erased(meter) SELECT DISTINCT meter FROM gone ON CONFLICT DO NOTHING)
            SELECT count(*) FROM gone")
            .bind(&meters).bind(&subscriptions).bind(&unconditional).bind(&lookup.expired).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        result.deleted += u64::try_from(removed).map_err(|_| upstream())?;
    }
    Ok(result)
}

/// Run both owners' retention passes after an explicitly advanced test clock.
pub async fn run_purge(app: &App) -> Result<(), Problem> {
    sweep(app).await.map(|_| ())
}

pub(super) async fn purge(State(app): State<App>) -> Result<Json<Sweep>, Problem> {
    sweep(&app).await.map(Json)
}

/// Reconcile against dispatch and open objections at startup and hourly. Each retry
/// starts from a live projection; a failed billing lookup never authorises deletion.
pub async fn purge_worker(app: App) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        match sweep(&app).await {
            Err(problem) => tracing::warn!(code = problem.code(), "EVN retention sweep deferred"),
            Ok(result) => tracing::info!(
                deleted = result.deleted,
                classified_deleted = result.classified_deleted,
                awaiting_dispatch = result.awaiting_dispatch,
                awaiting_invoice = result.awaiting_invoice,
                "EVN retention sweep complete"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn retention_uses_dispatch_calendar_months_and_an_unresolved_timely_objection() {
        let sent = Some("2026-08-31");
        assert!(!expired(None, None, date!(2028 - 07 - 31)).unwrap());
        assert!(!expired(sent, None, date!(2027 - 02 - 27)).unwrap());
        assert!(!expired(sent, None, date!(2027 - 02 - 28)).unwrap());
        assert!(expired(sent, None, date!(2027 - 03 - 01)).unwrap());
        assert!(!expired(sent, Some("2027-02-27"), date!(2028 - 12 - 31)).unwrap());
        assert!(!expired(sent, Some("2027-02-28"), date!(2028 - 12 - 31)).unwrap());
        assert!(expired(sent, Some("2027-03-01"), date!(2028 - 12 - 31)).unwrap());
    }
}
