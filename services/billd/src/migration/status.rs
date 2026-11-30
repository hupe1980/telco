//! Pilot timings use recorded instants. Invoice periods and cutover dates are business dates.
use serde_json::Value;
use sqlx::PgPool;

/// A receipt for the operator, including elapsed times when both events have occurred.
pub async fn read(pool: &PgPool) -> Result<Option<Value>, sqlx::Error> {
    let receipt: Option<sqlx::types::Json<Value>> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'snapshot_digest',m.digest,'register_digest',m.approval->'register_digest','ready',m.ready,'approved_by',m.started_by,
           'validated_at_epoch',m.approval->'validated_at_epoch',
           'accepted_at',m.started_at,'released_at',m.finished_at,
           'first_invoice',b.number,'first_invoice_at',b.recorded_at,
           'seconds_to_acceptance',floor(extract(epoch FROM m.started_at))::bigint
                - (m.approval->>'validated_at_epoch')::bigint,
           'seconds_to_first_invoice',floor(extract(epoch FROM b.recorded_at-m.started_at))::bigint)
         FROM migration_cutover m
         LEFT JOIN LATERAL (
           SELECT bills.number,f.recorded_at FROM migration_accounts a
           JOIN bills ON bills.billing_account_id=a.account AND bills.period>=a.first_live
           JOIN facts f ON f.subject='bill/'||bills.id::text AND f.kind='bill-sealed'
           WHERE bills.kind<>'credit-note' ORDER BY f.recorded_at,bills.number LIMIT 1
         ) b ON true",
    )
    .fetch_optional(pool)
    .await?;
    Ok(receipt.map(|r| r.0))
}

/// Stable identity provisioned by the schema owner for this billing destination.
pub async fn destination(pool: &PgPool) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT id::text FROM migration_destination WHERE singleton")
        .fetch_one(pool)
        .await
}
