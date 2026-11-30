use crate::{App, Problem, missing};
use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Value, json};
use telco_core::Period;
use telco_service::extract::{Id, Params};
use uuid::Uuid;

const SUMMARY: &str = "(to_jsonb(s)-'subscriber'-'charging_id'-'consumer'-'tariff'-'pool_id') || jsonb_build_object('book',tariff->>'book','book_hash',tariff->>'book_hash','plan',tariff->>'plan','status',CASE WHEN status='open' AND grace_until<=$1 THEN 'expired' WHEN status='open' AND valid_until<=$1 THEN 'grace' ELSE status END)";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    before: Option<Uuid>,
}
pub(crate) async fn list(
    State(s): State<App>,
    Params(q): Params<Page>,
) -> Result<Json<Value>, Problem> {
    let sql = format!(
        "SELECT {SUMMARY} FROM sessions s WHERE ($2::uuid IS NULL OR id<$2) ORDER BY id DESC LIMIT 101"
    );
    let mut rows: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(s.unix_seconds())
        .bind(q.before)
        .fetch_all(&s.pool)
        .await?;
    let next = if rows.len() > 100 {
        rows.pop();
        rows.last().map(|v| v["id"].clone())
    } else {
        None
    };
    Ok(Json(json!({"sessions":rows,"next":next})))
}
pub(crate) async fn detail(
    State(s): State<App>,
    Id(id): Id,
    Params(q): Params<History>,
) -> Result<Json<Value>, Problem> {
    let sql = format!("SELECT {SUMMARY} FROM sessions s WHERE id=$2");
    let mut v: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(s.unix_seconds())
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(missing)?;
    let rows:Vec<Value>=sqlx::query_scalar("SELECT (to_jsonb(i)-'session'-'request'-'response') || jsonb_build_object('correlation',CASE WHEN report_id IS NULL THEN 'none' WHEN r.delivered THEN 'reported' ELSE 'pending' END)
                FROM invocations i
                LEFT
                JOIN reports r ON r.id=i.report_id
                WHERE session=$1 AND ($2::bigint IS NULL OR sequence<$2)
                ORDER BY sequence DESC
                LIMIT 101")
        .bind(id)
        .bind(q.before)
        .fetch_all(&s.pool).await?;
    v["next"] = if rows.len() > 100 {
        rows[99]["sequence"].clone()
    } else {
        Value::Null
    };
    v["history"] = json!(rows.into_iter().take(100).collect::<Vec<_>>());
    Ok(Json(v))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct History {
    before: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Month {
    month: Option<Period>,
}
pub(crate) async fn metrics(
    State(s): State<App>,
    Params(q): Params<Month>,
) -> Result<Json<Value>, Problem> {
    let month = q.month.unwrap_or_else(|| Period::containing(s.today()));
    let correlation: Value = s
        .remote(
            reqwest::Method::GET,
            format!(
                "{}/online-charging/reconciliation?month={month}",
                s.billd_url
            ),
            None,
        )
        .await?;
    let mut channels = Vec::new();
    for (unit, channel) in [("bytes", "data"), ("count", "api")] {
        let mut v:Value=sqlx::query_scalar("SELECT jsonb_build_object('delivered_cents',COALESCE(sum(settled_cents),0),'funded_cents',COALESCE(sum(funded_cents),0),'excess_cents',COALESCE(sum(excess_cents),0))
                FROM invocations i
                JOIN sessions s ON s.id=i.session
                WHERE s.day BETWEEN $1 AND $2 AND s.unit=$3")
        .bind(month.first_day())
        .bind(month.last_day())
        .bind(unit)
        .fetch_one(&s.pool).await?;
        let timing:Value=sqlx::query_scalar(
            "WITH bins AS (SELECT latency_ms,sum(attempts) AS n,COALESCE(sum(attempts) FILTER(WHERE refused),0) AS refused
                FROM decision_counts WHERE day BETWEEN $1 AND $2 AND channel=$3 GROUP BY latency_ms),
             ranks AS (SELECT *,sum(n) OVER(ORDER BY latency_ms) AS accumulated,sum(n) OVER() AS total FROM bins)
             SELECT jsonb_build_object('decisions',COALESCE(sum(n),0),'refusals',COALESCE(sum(refused),0),
                'p50_ms',min(latency_ms) FILTER(WHERE accumulated*100>=total*50),
                'p95_ms',min(latency_ms) FILTER(WHERE accumulated*100>=total*95),
                'p99_ms',min(latency_ms) FILTER(WHERE accumulated*100>=total*99)) FROM ranks")
            .bind(month.first_day()).bind(month.last_day()).bind(channel).fetch_one(&s.pool).await?;
        if let (Some(out), Value::Object(fields)) = (v.as_object_mut(), timing) {
            out.extend(fields);
        }
        let (hold,open,pending):(i64,bool,bool)=sqlx::query_as("SELECT COALESCE(sum(held_cents),0)::bigint,COALESCE(bool_or(status IN ('open','opening') OR reported_units>used_units),false),EXISTS(SELECT
                FROM reports r
                JOIN invocations i ON i.report_id=r.id
                JOIN sessions t ON t.id=i.session
                WHERE r.day BETWEEN $1 AND $2 AND t.unit=$3 AND NOT r.delivered)
                FROM sessions
                WHERE day BETWEEN $1 AND $2 AND unit=$3")
        .bind(month.first_day())
        .bind(month.last_day())
        .bind(unit)
        .fetch_one(&s.pool).await?;
        let r = &correlation["channels"][channel];
        let unmatched = ["unmatched", "conflicting", "pending_reports"]
            .iter()
            .try_fold(0_i64, |acc, k| acc.checked_add(r[k].as_i64()?))
            .ok_or_else(crate::unavailable)?;
        v["channel"] = json!(channel);
        v["unmatched_reports"] = json!(unmatched);
        v["held_cents"] = json!(hold);
        v["missing_copies"] = json!(
            r["missing_copies"]
                .as_i64()
                .ok_or_else(crate::unavailable)?
        );
        v["provisional"] = json!(open || pending || unmatched > 0);
        channels.push(v);
    }
    Ok(Json(json!({"month":month,"channels":channels})))
}
