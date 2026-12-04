//! Deliver the durable cancellation receipt to an operator's transactional mail adapter.
use reqwest::Client;
use serde_json::{Value, json};
use sqlx::PgPool;
use telco_service::problem::Problem;
use uuid::Uuid;

/// The adapter must deduplicate by the declaration UUID and acknowledge durable
/// acceptance with its nonempty dispatch reference. A lost response can be replayed.
pub async fn dispatch(
    pool: &PgPool,
    client: &Client,
    url: &str,
    token: &str,
) -> Result<usize, Problem> {
    let mut delivered = 0;
    for _ in 0..20 {
        let mut tx = telco_service::provenance::begin(pool).await?;
        let row:Option<(Uuid,String,String)>=sqlx::query_as(
            "SELECT id,declaration->>'email',receipt FROM cancellation_declarations WHERE delivered_at IS NULL
             AND next_attempt<=clock_timestamp() ORDER BY next_attempt,id LIMIT 1 FOR UPDATE SKIP LOCKED"
        ).fetch_optional(&mut *tx).await?;
        let Some((id, to, text)) = row else {
            break;
        };
        let response=client.post(url).bearer_auth(token).header("Idempotency-Key",id.to_string())
            .json(&json!({"id":id,"to":to,"subject":"Eingangsbestätigung Ihrer Kündigung","text":text})).send().await;
        let reference = match response {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().and_then(|v| {
                v["reference"]
                    .as_str()
                    .filter(|r| !r.trim().is_empty() && r.len() <= 160)
                    .map(str::to_owned)
            }),
            _ => None,
        };
        if let Some(receipt) = reference {
            sqlx::query("UPDATE cancellation_declarations SET delivered_at=clock_timestamp(),delivery_reference=$2,delivery_attempts=delivery_attempts+1 WHERE id=$1")
                .bind(id).bind(receipt).execute(&mut *tx).await?;
            delivered += 1;
        } else {
            sqlx::query("UPDATE cancellation_declarations SET next_attempt=clock_timestamp()+make_interval(secs=>least(1800,5*(1<<least(delivery_attempts,9)))),delivery_attempts=delivery_attempts+1 WHERE id=$1")
                .bind(id).execute(&mut *tx).await?;
            tracing::warn!(declaration=%id,"confirmation delivery pending");
        }
        tx.commit().await?;
    }
    Ok(delivered)
}
