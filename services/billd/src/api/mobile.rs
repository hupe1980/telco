//! Normalized final mobile records and their immutable source receipts.
use std::collections::{BTreeMap, BTreeSet};

use axum::{Extension, Json, extract::State};
use mediation::{
    ChangeCondition, ContainerSet, Octets, RatingGroup, ServiceDataContainer, VolumePair,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Acquire, FromRow, Postgres, Transaction};
use telco_core::period::{date_str, opt_date_str};
use telco_core::units::Measure;
use telco_service::auth::Caller;
use time::Date;
use uuid::Uuid;

use super::{AppState, Body, Id, Params, Problem, meter};
use crate::billing::{USAGE_BATCH_LIMIT, UsageIn, lock_usage_accounts, store_call};
use crate::mobile_policy::{self, NetworkContext};

type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    version: u8,
    records: Vec<Record>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: Uuid,
    subscription: Uuid,
    #[serde(with = "date_str")]
    service_date: Date,
    network: NetworkContext,
    unit: String,
    quantity: i64,
    containers: Vec<Container>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Container {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    online_report: Option<Uuid>,
    rating_group: u32,
    quantity: i64,
}

fn invalid() -> Problem {
    Problem::invalid(
        "request.invalid",
        "Datensatz, Einheit oder Kontrollsumme ungültig.",
    )
}

fn conflict() -> Problem {
    Problem::conflict(
        "usage.conflict",
        "Die Kennung ist mit anderen Daten belegt.",
    )
}

fn measure(unit: &str) -> Option<Measure> {
    match unit {
        "bytes" => Some(Measure::Bytes),
        "seconds" => Some(Measure::Seconds),
        "messages" => Some(Measure::Count),
        _ => None,
    }
}

impl Record {
    fn validate(&self, today: Date) -> Result<(), Problem> {
        let mut groups = BTreeSet::new();
        let mut total = 0_i64;
        let mut data = Vec::new();
        for c in &self.containers {
            if !groups.insert(c.rating_group) || c.quantity < 0 {
                return Err(invalid());
            }
            total = total.checked_add(c.quantity).ok_or_else(invalid)?;
            if self.unit == "bytes" {
                let bytes = u64::try_from(c.quantity).map_err(|_| invalid())?;
                data.push(
                    ServiceDataContainer::new(
                        RatingGroup::new(c.rating_group),
                        ChangeCondition::RecordClosure,
                    )
                    .with_volume(VolumePair::new(Octets::new(bytes), Octets::new(0))),
                );
            }
        }
        if self.unit == "bytes"
            && ContainerSet::from(data).checked_total()
                != Some(VolumePair::new(
                    Octets::new(u64::try_from(self.quantity).map_err(|_| invalid())?),
                    Octets::new(0),
                ))
        {
            return Err(invalid());
        }
        if !self.network.valid_codes()
            || groups.is_empty()
            || self.service_date > today
            || total != self.quantity
            || measure(&self.unit).is_none()
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Batch {
    fn validate(&mut self, today: Date) -> Result<(), Problem> {
        if self.version != 1
            || self.records.is_empty()
            || self
                .records
                .iter()
                .map(|r| r.containers.len())
                .sum::<usize>()
                > USAGE_BATCH_LIMIT
        {
            return Err(invalid());
        }
        for r in &mut self.records {
            r.validate(today)?;
            r.containers.sort_by_key(|c| c.rating_group);
        }
        self.records.sort_by_key(|r| r.id);
        Ok(())
    }
}

fn fingerprint(value: &impl Serialize) -> Result<Vec<u8>, Problem> {
    Ok(Sha256::digest(serde_json::to_vec(value).map_err(|_| invalid())?).to_vec())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mapping {
    source: String,
    rating_group: u32,
    unit: String,
    kind: String,
    #[serde(with = "date_str")]
    from: Date,
}

pub(super) async fn mapping(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(m): Body<Mapping>,
) -> Result<Json<Value>, Problem> {
    if !telco_service::delivery::is_name(&m.source)
        || m.kind.is_empty()
        || m.kind.len() > 64
        || !m
            .kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || measure(&m.unit).is_none()
    {
        return Err(invalid());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query(
        "INSERT INTO mobile_mappings(id,source,rating_group,unit,kind,valid_from,operator)
        VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&m.source)
    .bind(i64::from(m.rating_group))
    .bind(&m.unit)
    .bind(&m.kind)
    .bind(m.from)
    .bind(&c.name)
    .execute(&mut *tx)
    .await?;
    let same: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM mobile_mappings WHERE id=$1 AND source=$2 AND rating_group=$3 AND unit=$4 AND kind=$5 AND valid_from=$6)")
        .bind(id)
        .bind(m.source)
        .bind(i64::from(m.rating_group))
        .bind(m.unit)
        .bind(m.kind)
        .bind(m.from)
        .fetch_one(&mut *tx).await?;
    if !same {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
}

#[derive(FromRow)]
struct Row {
    online_report: Option<Uuid>,
    id: Uuid,
    source: String,
    record_id: Uuid,
    subscription_id: Uuid,
    used_on: Date,
    rating_group: i64,
    unit: String,
    quantity: i64,
    network: sqlx::types::Json<NetworkContext>,
    status: String,
    reason: String,
}

/// A roaming override and the source mapping must agree with the signed tariff.
fn priced(
    book: &telco_core::PriceBook,
    plan: &telco_core::book::Plan,
    class: &mobile_policy::Classification,
    unit: Option<Measure>,
    mapped: &str,
    kind: &str,
) -> bool {
    if class.zone == "intra-eu" {
        let required = match unit {
            Some(Measure::Seconds) => telco_core::book::Eu::Call,
            Some(Measure::Count) => telco_core::book::Eu::Sms,
            _ => return false,
        };
        if book.kind(kind).and_then(|k| k.eu) != Some(required) {
            return false;
        }
    }
    book.kind(mapped).map(|k| k.measure) == unit
        && book.kind(kind).map(|k| k.measure) == unit
        && (plan.included.contains(kind) || plan.usage_for(kind).is_some())
}

async fn admit(
    s: &AppState,
    tx: &mut Tx<'_>,
    row: &Row,
    today: Date,
) -> Result<Option<&'static str>, Problem> {
    let mapping: Option<(Uuid, String)> = sqlx::query_as("SELECT id,kind FROM mobile_mappings WHERE source=$1 AND rating_group=$2 AND unit=$3 AND valid_from<=$4 ORDER BY valid_from DESC LIMIT 1")
        .bind(&row.source)
        .bind(row.rating_group)
        .bind(&row.unit)
        .bind(row.used_on)
        .fetch_optional(&mut **tx).await?;
    let Some((mapping_id, mapped)) = mapping else {
        return Ok(Some("unmapped-group"));
    };
    let class = match mobile_policy::classify(row.used_on, &row.network, &row.unit) {
        Ok(class) => class,
        Err(e) => return Ok(Some(e.code())),
    };
    let tariff: Option<(String, String)> = sqlx::query_as("SELECT p.book_version,p.plan FROM plan_slices p JOIN subscriptions s ON s.id=p.subscription_id
        WHERE p.subscription_id=$1 AND p.valid @> $2::date AND s.active_from <= $2 AND (s.ends_on IS NULL OR s.ends_on >= $2)")
        .bind(row.subscription_id)
        .bind(row.used_on)
        .fetch_optional(&mut **tx).await?;
    let Some((reference, plan_id)) = tariff else {
        return Ok(Some("no-active-tariff"));
    };
    let Some(book) = s.books.get(&reference) else {
        return Ok(Some("no-active-tariff"));
    };
    let Some(plan) = book.plan(&plan_id) else {
        return Ok(Some("no-active-tariff"));
    };
    let kind = class.kind.unwrap_or(&mapped);
    if !priced(book, plan, &class, measure(&row.unit), &mapped, kind) {
        return Ok(Some("unpriced-kind"));
    }
    let usage = UsageIn {
        online_report: row.online_report,
        subscription: row.subscription_id,
        id: format!("mobile:{}", row.id),
        kind: kind.to_owned(),
        date: row.used_on,
        quantity: u64::try_from(row.quantity).map_err(|_| invalid())?,
    };
    if crate::online::copy(tx, &s.books, &row.source, today, &usage)
        .await?
        .is_some()
    {
        sqlx::query("UPDATE mobile_usage SET status='reconciliation',reason='online-copy',kind=$2,mapping_id=$3,book_version=$4,book_hash=$5,plan=$6,zone=$7,revision=$8 WHERE id=$1")
        .bind(row.id).bind(kind).bind(mapping_id).bind(reference).bind(book.hash()).bind(plan_id).bind(class.zone).bind(class.revision)
        .execute(&mut **tx).await?;
        return Ok(Some("online-copy"));
    }
    // Both the network evidence and the usage insert must roll back when the
    // sealed period refuses this container. The outer transaction retains its hold.
    let mut save = tx.begin().await?;
    if let Err(e) = mobile_policy::control(
        &mut save,
        &row.source,
        row.subscription_id,
        &row.record_id.to_string(),
        row.used_on,
        &row.network,
        &class,
        &row.unit,
        &plan_id,
        book.hash(),
    )
    .await?
    {
        save.rollback().await?;
        return Ok(Some(e.code()));
    }
    if let Err(e) = store_call(&mut save, today, &usage).await {
        save.rollback().await?;
        return if e.code() == "usage.period-closed" {
            Ok(Some("period-closed"))
        } else {
            Err(e)
        };
    }
    sqlx::query("UPDATE mobile_usage SET status='accepted',reason='accepted',usage_id=$2,kind=$3,zone=$4,revision=$5,book_version=$6,book_hash=$7,plan=$8,mapping_id=$9 WHERE id=$1")
        .bind(row.id)
        .bind(usage.id)
        .bind(kind)
        .bind(class.zone)
        .bind(class.revision)
        .bind(reference)
        .bind(book.hash())
        .bind(plan_id)
        .bind(mapping_id)
        .execute(&mut *save).await?;
    save.commit().await?;
    Ok(None)
}

async fn process(
    s: &AppState,
    tx: &mut Tx<'_>,
    row: &Row,
    today: Date,
) -> Result<&'static str, Problem> {
    if let Some(reason) = admit(s, tx, row, today).await? {
        sqlx::query("UPDATE mobile_usage SET reason=$2 WHERE id=$1")
            .bind(row.id)
            .bind(reason)
            .execute(&mut **tx)
            .await?;
        Ok(reason)
    } else {
        Ok("accepted")
    }
}

async fn lock_subscriptions(tx: &mut Tx<'_>, subs: &[Uuid]) -> Result<(), Problem> {
    lock_usage_accounts(tx, subs.iter().copied()).await?;
    sqlx::query("SELECT id FROM subscriptions WHERE id=ANY($1) ORDER BY id FOR UPDATE")
        .bind(subs)
        .fetch_all(&mut **tx)
        .await?;
    Ok(())
}

async fn new_record(tx: &mut Tx<'_>, source: &str, record: &Record) -> Result<bool, Problem> {
    let hash = fingerprint(record)?;
    let inserted = sqlx::query("INSERT INTO mobile_records(source,record_id,fingerprint) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(source)
        .bind(record.id)
        .bind(&hash)
        .execute(&mut **tx).await?.rows_affected()==1;
    if !inserted {
        let existing: Vec<u8> = sqlx::query_scalar(
            "SELECT fingerprint FROM mobile_records WHERE source=$1 AND record_id=$2",
        )
        .bind(source)
        .bind(record.id)
        .fetch_one(&mut **tx)
        .await?;
        if existing != hash {
            return Err(conflict());
        }
    }
    Ok(inserted)
}

pub(super) async fn import(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(batch_id): Id,
    Body(mut batch): Body<Batch>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    batch.validate(today)?;
    let digest = fingerprint(&batch)?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,12))")
        .bind(format!("{}:{batch_id}", c.name))
        .execute(&mut *tx)
        .await?;
    let previous: Option<(Vec<u8>, Value)> =
        sqlx::query_as("SELECT fingerprint,receipt FROM mobile_batches WHERE source=$1 AND id=$2")
            .bind(&c.name)
            .bind(batch_id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((prior, receipt)) = previous {
        return if prior == digest {
            Ok(Json(receipt))
        } else {
            Err(conflict())
        };
    }
    let subs: Vec<_> = batch.records.iter().map(|r| r.subscription).collect();
    lock_subscriptions(&mut tx, &subs).await?;
    let mut touched = BTreeSet::new();
    let mut rows = Vec::new();
    let mut quantities = BTreeMap::<&str, BTreeMap<&str, i64>>::new();
    for record in &batch.records {
        let inserted = new_record(&mut tx, &c.name, record).await?;
        for child in &record.containers {
            let (id, status, reason) = if inserted {
                let row: Row = sqlx::query_as("INSERT INTO mobile_usage(id,source,record_id,subscription_id,used_on,received_on,rating_group,unit,quantity,network,online_report,status,reason)
                    VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'held','pending') RETURNING *")
                    .bind(Uuid::now_v7())
        .bind(&c.name)
        .bind(record.id)
        .bind(record.subscription)
        .bind(record.service_date)
        .bind(today)
                    .bind(i64::from(child.rating_group))
        .bind(&record.unit)
        .bind(child.quantity)
        .bind(sqlx::types::Json(&record.network))
        .bind(child.online_report)
        .fetch_one(&mut *tx).await?;
                let reason = process(&s, &mut tx, &row, today).await?;
                let status = if reason == "accepted" {
                    touched.insert((
                        row.subscription_id,
                        telco_core::Period::containing(row.used_on).first_day(),
                    ));
                    "accepted"
                } else if reason == "online-copy" {
                    "reconciliation"
                } else {
                    "held"
                };
                (row.id, status, reason)
            } else {
                let id: Uuid = sqlx::query_scalar("SELECT id FROM mobile_usage WHERE source=$1 AND record_id=$2 AND rating_group=$3")
        .bind(&c.name)
        .bind(record.id)
        .bind(i64::from(child.rating_group))
        .fetch_one(&mut *tx).await?;
                (id, "duplicate", "duplicate")
            };
            let total = quantities
                .entry(status)
                .or_default()
                .entry(&record.unit)
                .or_default();
            *total = total.checked_add(child.quantity).ok_or_else(invalid)?;
            rows.push(json!({"id":id,"record_id":record.id,"rating_group":child.rating_group,"unit":record.unit,"quantity":child.quantity.to_string(),"status":status,"reason":reason}));
        }
    }
    for (sub, day) in touched {
        meter::observe(&mut tx, &s.books, sub, day, today).await?;
    }
    let receipt = json!({"id":batch_id,"rows":rows,"quantities":quantities});
    sqlx::query("INSERT INTO mobile_batches(source,id,fingerprint,receipt) VALUES($1,$2,$3,$4)")
        .bind(c.name)
        .bind(batch_id)
        .bind(digest)
        .bind(&receipt)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(receipt))
}

async fn locked_row(tx: &mut Tx<'_>, id: Uuid) -> Result<Row, Problem> {
    let sub: Uuid = sqlx::query_scalar("SELECT subscription_id FROM mobile_usage WHERE id=$1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| Problem::not_found("Mobilfunkdatensatz"))?;
    lock_subscriptions(tx, &[sub]).await?;
    Ok(
        sqlx::query_as("SELECT * FROM mobile_usage WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?,
    )
}

pub(super) async fn retry(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let row = locked_row(&mut tx, id).await?;
    if row.status == "reconciliation" {
        return Ok(Json(
            json!({"id":id,"status":"reconciliation","reason":"online-copy"}),
        ));
    }
    if row.status == "excluded" {
        return Err(Problem::conflict(
            "usage.conflict",
            "Der Datensatz wurde bereits mit Beleg ausgeschlossen.",
        ));
    }
    let reason = if row.status == "accepted" {
        "accepted"
    } else {
        let reason = process(&s, &mut tx, &row, today).await?;
        if reason == "accepted" {
            meter::observe(&mut tx, &s.books, row.subscription_id, row.used_on, today).await?;
        }
        sqlx::query(
            "INSERT INTO mobile_retries(usage,operator,processed_on,outcome) VALUES($1,$2,$3,$4)",
        )
        .bind(id)
        .bind(c.name)
        .bind(today)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
        reason
    };
    tx.commit().await?;
    Ok(Json(
        json!({"id":id,"status":if reason=="accepted" {"accepted"}else if reason=="online-copy"{"reconciliation"}else{"held"},"reason":reason}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    #[serde(default, with = "opt_date_str")]
    cohort: Option<Date>,
    scope: Option<String>,
    after: Option<Uuid>,
    source: Option<String>,
}

pub(super) async fn holds(
    State(s): State<AppState>,
    Params(q): Params<Query>,
) -> Result<Json<Value>, Problem> {
    let cohort = match q.scope.as_deref() {
        None | Some("cohort") => Some(q.cohort.unwrap_or_else(|| s.today())),
        Some("open") if q.cohort.is_none() => None,
        _ => return Err(invalid()),
    };
    // One snapshot keeps the units, cohort and work queue consistent while
    // another operator releases a hold.
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let summary: Value = sqlx::query_scalar("SELECT jsonb_build_object(
        'received_records',count(DISTINCT (source,record_id)),
        'held_records',count(DISTINCT (source,record_id)) FILTER(WHERE status='held'),
        'oldest_held_on',min(received_on) FILTER(WHERE status='held'),
        'held_quantities',jsonb_build_object('bytes',COALESCE(sum(quantity) FILTER(WHERE status='held' AND unit='bytes'),0)::text,
        'seconds',COALESCE(sum(quantity) FILTER(WHERE status='held' AND unit='seconds'),0)::text,
        'messages',COALESCE(sum(quantity) FILTER(WHERE status='held' AND unit='messages'),0)::text))
        FROM mobile_usage WHERE ($1::date IS NULL OR received_on=$1) AND ($2::text IS NULL OR source=$2)")
        .bind(cohort)
        .bind(&q.source)
        .fetch_one(&mut *tx).await?;
    let mut rows: Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('id',id,'subscription_id',subscription_id,'record_id',record_id,
        'used_on',used_on,'received_on',received_on,'source',source,'rating_group',rating_group,'unit',unit,'quantity',quantity::text,'reason',reason)
        FROM mobile_usage WHERE ($1::date IS NULL OR received_on=$1) AND ($2::text IS NULL OR source=$2) AND status='held'
        AND ($3::uuid IS NULL OR id>$3) ORDER BY id LIMIT 51")
        .bind(cohort)
        .bind(&q.source)
        .bind(q.after)
        .fetch_all(&mut *tx).await?;
    let next = if rows.len() > 50 {
        rows.pop();
        rows.last().map(|r| r["id"].clone())
    } else {
        None
    };
    tx.commit().await?;
    let mut page = summary;
    page["cohort"] = json!(cohort.map(|d| d.to_string()));
    page["holds"] = json!(rows);
    page["next"] = json!(next);
    Ok(Json(page))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Disposition {
    outcome: String,
    evidence: Uuid,
}

/// Close a non-billable source record with an auditable external evidence reference.
pub(super) async fn exclude(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(d): Body<Disposition>,
) -> Result<Json<Value>, Problem> {
    if !matches!(
        d.outcome.as_str(),
        "invalid-source" | "confirmed-duplicate" | "externally-settled"
    ) || d.evidence.is_nil()
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Gültigen Ausschlussgrund und Beleg angeben.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let row = locked_row(&mut tx, id).await?;
    match row.status.as_str() {
        "held" => {
            if d.outcome == "externally-settled"
                && !matches!(
                    row.reason.as_str(),
                    "network.outside-profile" | "destination.outside-profile" | "period-closed"
                )
            {
                return Err(Problem::invalid(
                    "request.invalid",
                    "Eine externe Abrechnung ist nur außerhalb des Tarifgebiets oder nach Abschluss des Zeitraums möglich.",
                ));
            }
            sqlx::query("INSERT INTO mobile_dispositions(usage,evidence,outcome,operator,decided_on) VALUES($1,$2,$3,$4,$5)")
                .bind(id).bind(d.evidence).bind(&d.outcome).bind(&c.name).bind(s.today()).execute(&mut *tx).await?;
            sqlx::query("UPDATE mobile_usage SET status='excluded',reason=$2 WHERE id=$1")
                .bind(id)
                .bind(&d.outcome)
                .execute(&mut *tx)
                .await?;
        }
        "excluded" => {
            let same: bool = sqlx::query_scalar(
                "SELECT evidence=$2 AND outcome=$3 FROM mobile_dispositions WHERE usage=$1",
            )
            .bind(id)
            .bind(d.evidence)
            .bind(&d.outcome)
            .fetch_one(&mut *tx)
            .await?;
            if !same {
                return Err(conflict());
            }
        }
        _ => {
            return Err(Problem::conflict(
                "usage.conflict",
                "Ein bereits abgerechneter oder angenommener Datensatz kann nicht ausgeschlossen werden.",
            ));
        }
    }
    tx.commit().await?;
    Ok(Json(
        json!({"id":id,"status":"excluded","reason":d.outcome}),
    ))
}
