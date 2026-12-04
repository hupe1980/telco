//! The mediation service reads the amounts frozen on the invoice and separately attested dispatch.
use super::{AppState, Body, Id, Problem, voice::valid_id};
use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use time::Date;
use uuid::Uuid;

pub(crate) async fn store_shares(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
    bill: &telco_core::bill::Composed,
) -> Result<(), Problem> {
    let positions: BTreeMap<_, _> = bill
        .totals
        .lines
        .iter()
        .enumerate()
        .flat_map(|(i, l)| l.charges.iter().map(move |c| (c, i)))
        .collect();
    let mut records = Vec::new();
    let mut lines = Vec::new();
    let mut units = Vec::new();
    let mut amounts = Vec::new();
    for c in &bill.charges {
        if let Some(index) = positions.get(&c.charge.id) {
            for share in &c.charge.trace.call_shares.entries {
                if valid_id(&share.id) {
                    records.push(&share.id);
                    lines.push(i32::try_from(*index).map_err(|_| {
                        Problem::invalid("request.invalid", "Zu viele Rechnungspositionen.")
                    })?);
                    units.push(i64::try_from(share.units).map_err(|_| {
                        Problem::invalid("request.invalid", "Gesprächsmenge zu groß.")
                    })?);
                    amounts.push(share.amount);
                }
            }
        }
    }
    if !records.is_empty() {
        sqlx::query("INSERT INTO voice_line_shares(bill,record,line,billed_units,amount) SELECT $1,* FROM unnest($2::text[],$3::int[],$4::bigint[],$5::numeric[])")
            .bind(id).bind(records).bind(lines).bind(units).bind(amounts).execute(conn).await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Dispatch {
    #[serde(with = "telco_core::period::date_str")]
    dispatched_on: Date,
    reference: String,
}
pub(super) async fn dispatch(
    State(s): State<AppState>,
    Id(bill): Id,
    Body(proof): Body<Dispatch>,
) -> Result<StatusCode, Problem> {
    let sealed: Date =
        sqlx::query_scalar("SELECT sealed_on FROM bills WHERE id=$1 AND kind<>'credit-note'")
            .bind(bill)
            .fetch_optional(&s.pool)
            .await?
            .ok_or_else(|| Problem::not_found("Rechnung"))?;
    if proof.dispatched_on < sealed
        || proof.dispatched_on > s.today()
        || !(1..=256).contains(&proof.reference.len())
        || proof.reference.trim().is_empty()
        || proof.reference.chars().any(char::is_control)
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Ungültiger Versandnachweis.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("INSERT INTO invoice_dispatches(bill,dispatched_on,reference) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
        .bind(bill).bind(proof.dispatched_on).bind(&proof.reference).execute(&mut *tx).await?;
    let same: bool = sqlx::query_scalar(
        "SELECT dispatched_on=$2 AND reference=$3 FROM invoice_dispatches WHERE bill=$1",
    )
    .bind(bill)
    .bind(proof.dispatched_on)
    .bind(proof.reference)
    .fetch_one(&mut *tx)
    .await?;
    if !same {
        return Err(Problem::conflict(
            "bill.dispatch-conflict",
            "Für diese Rechnung liegt bereits ein anderer Versandnachweis vor.",
        ));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// Read the invoice, dispute status and exact shares in a single PostgreSQL snapshot.
// Lookup restricts both the invoice set and its returned usage to the supplied IDs.
const FACTS:&str="WITH selected AS (
    SELECT b.id,b.number,b.billing_account_id,b.prices,b.period FROM bills b WHERE b.kind<>'credit-note'
    AND (b.id=$1 OR ($1 IS NULL AND b.id IN (SELECT bill_id FROM usage WHERE usage_id=ANY($2))))
)
SELECT jsonb_build_object('id',b.id,'number',b.number,'account',b.billing_account_id,'prices',b.prices,'period',b.period,
    'dispatched_on',d.dispatched_on,'records',COALESCE((
      SELECT jsonb_agg(jsonb_build_object('id',u.usage_id,'subscription',u.subscription_id,'billed_units',a.units,
        'amount',a.amount,'lines',a.lines,'open_objection_on',o.open_on) ORDER BY u.used_on,u.usage_id)
      FROM usage u CROSS JOIN LATERAL (
          SELECT COALESCE(sum(s.billed_units),0) AS units, COALESCE(sum(s.amount),0)::numeric(30,2)::text AS amount,
                 COALESCE(array_agg(s.line ORDER BY s.line),'{}') AS lines
          FROM voice_line_shares s WHERE s.bill=b.id AND s.record=u.usage_id
      ) a LEFT JOIN voice_open_objections o ON o.bill=b.id AND o.record=u.usage_id WHERE u.bill_id=b.id AND u.usage_id LIKE 'voice:%' AND ($2::text[] IS NULL OR u.usage_id=ANY($2))
    ),'[]'::jsonb))
FROM selected b LEFT JOIN invoice_dispatches d ON d.bill=b.id ORDER BY b.number";

pub(super) async fn invoice(State(s): State<AppState>, Id(id): Id) -> Result<Json<Value>, Problem> {
    sqlx::query_scalar(FACTS)
        .bind(id)
        .bind(Option::<Vec<String>>::None)
        .fetch_optional(&s.pool)
        .await?
        .map(Json)
        .ok_or_else(|| Problem::not_found("Rechnung"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lookup {
    ids: Vec<String>,
}
pub(super) async fn lookup(
    State(s): State<AppState>,
    Body(q): Body<Lookup>,
) -> Result<Json<Value>, Problem> {
    if q.ids.len() > super::super::billing::USAGE_BATCH_LIMIT
        || !q.ids.iter().all(|id| valid_id(id))
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Ungültige Gesprächskennungen.",
        ));
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let invoices: Vec<Value> = sqlx::query_scalar(FACTS)
        .bind(Option::<Uuid>::None)
        .bind(&q.ids)
        .fetch_all(&mut *tx)
        .await?;
    let expired:Vec<String>=sqlx::query_scalar("SELECT record FROM voice_dedup WHERE record=ANY($1)
        AND NOT EXISTS(SELECT FROM usage WHERE usage_id LIKE 'voice:%' AND usage_id=record) ORDER BY record")
        .bind(&q.ids).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"invoices":invoices,"expired":expired})))
}

/// Assign invoice-local aliases in the same lexical order as the feeder's keys. Both
/// the sealed traces and the expiring replay use these names, preserving rating order.
pub(crate) fn alias_calls(
    facts: &mut telco_core::replay::RatingFacts,
    billed: &mut telco_core::bill::Composed,
) -> bool {
    let keys: std::collections::BTreeSet<_> = facts
        .usage
        .iter()
        .map(|u| &u.record.id)
        .filter(|id| valid_id(id))
        .cloned()
        .collect();
    let aliases: BTreeMap<_, _> = keys
        .into_iter()
        .enumerate()
        .map(|(i, key)| (key, format!("voice:{i:016x}")))
        .collect();
    for u in &mut facts.usage {
        if let Some(alias) = aliases.get(&u.record.id) {
            u.record.id.clone_from(alias);
        }
    }
    for charge in &mut billed.charges {
        for id in &mut charge.charge.trace.usage {
            if let Some(alias) = aliases.get(id) {
                id.clone_from(alias);
            }
        }
    }
    !aliases.is_empty()
}

pub(super) async fn purge(State(s): State<AppState>) -> Result<Json<Value>, Problem> {
    Ok(Json(json!({"deleted":sweep(&s).await?})))
}

/// Delete only after the full six calendar months after dispatch, and only when
/// none of the affected invoice lines still has a timely unresolved objection.
pub(crate) async fn sweep(s: &AppState) -> Result<u64, Problem> {
    let mut deleted = 0;
    let today = s.today();
    loop {
        let mut tx = telco_service::provenance::begin(&s.pool).await?;
        let rows:Vec<(String,Uuid)>=sqlx::query_as(
          "SELECT u.usage_id,u.bill_id FROM usage u JOIN invoice_dispatches d ON d.bill=u.bill_id
           WHERE u.usage_id LIKE 'voice:%' AND (d.dispatched_on + interval '6 months')::date < $1
           AND NOT EXISTS(SELECT FROM voice_open_objections o WHERE o.bill=u.bill_id AND o.record=u.usage_id
             AND o.open_on <= (d.dispatched_on + interval '6 months')::date)
           ORDER BY u.bill_id,u.usage_id LIMIT 250 FOR UPDATE OF u SKIP LOCKED")
           .bind(today).fetch_all(&mut *tx).await?;
        if rows.is_empty() {
            return Ok(deleted);
        }
        let (records, bills): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        sqlx::query("DELETE FROM voice_replays WHERE bill_id=ANY($1)")
            .bind(&bills)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM bill_verification_links WHERE bill=ANY($1)")
            .bind(&bills)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM voice_line_shares WHERE bill=ANY($1) AND record=ANY($2)")
            .bind(&bills)
            .bind(&records)
            .execute(&mut *tx)
            .await?;
        deleted += sqlx::query("DELETE FROM usage WHERE bill_id=ANY($1) AND usage_id=ANY($2)")
            .bind(&bills)
            .bind(records)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
    }
}
