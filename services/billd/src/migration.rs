//! Prepare a fresh billing estate and atomically open its first live billing cycle.
pub mod status;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use telco_core::bill::{BillCharge, SubscriptionInput, UsageInput};
use telco_core::period::{Period, parse_date};
use time::Date;
use uuid::Uuid;

use crate::books::Registry;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;
// One namespace for this estate. Seal transactions may run concurrently. A transition
// waits for seals already underway, then excludes them until its transaction commits.
const LOCK: i64 = 0x7e1c_0008;

fn records<'a>(package: &'a Value, name: &str) -> Result<&'a [Value]> {
    package[name]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Paketabschnitt fehlt.".into())
}
fn string<'a>(record: &'a Value, key: &str) -> Result<&'a str> {
    record[key]
        .as_str()
        .ok_or_else(|| "Paketfeld fehlt.".into())
}
fn mapped(ids: &BTreeMap<String, Uuid>, id: &str) -> Result<Uuid> {
    ids.get(id)
        .copied()
        .ok_or_else(|| "Zuordnung fehlt.".into())
}

async fn lock(conn: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn may_seal(
    conn: &mut PgConnection,
    account: Uuid,
    period: Period,
) -> std::result::Result<bool, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
        .bind(LOCK)
        .execute(&mut *conn)
        .await?;
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM migration_cutover WHERE NOT ready)
        AND NOT EXISTS (SELECT FROM migration_accounts WHERE account=$1 AND first_live>$2)",
    )
    .bind(account)
    .bind(period.first_day())
    .fetch_one(conn)
    .await
}

async fn check_counters(conn: &mut PgConnection, package: &Value, install: bool) -> Result<()> {
    for row in records(package, "number_series")? {
        let series = string(row, "series")?;
        let next = row["next"]
            .as_i64()
            .filter(|v| *v > 0)
            .ok_or("Ungültige Belegnummer.")?;
        let existing: Option<i64> =
            sqlx::query_scalar("SELECT last FROM number_series WHERE series=$1 FOR UPDATE")
                .bind(series)
                .fetch_optional(&mut *conn)
                .await?;
        if existing.is_some_and(|last| last >= next) {
            return Err("Belegnummernkreis würde zurückgesetzt.".into());
        }
        if install {
            sqlx::query(
                "INSERT INTO number_series(series,last) VALUES($1,$2)
                ON CONFLICT(series) DO UPDATE SET last=EXCLUDED.last",
            )
            .bind(series)
            .bind(next - 1)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// Hold sealing before any imported contracts become visible. The same accepted
/// snapshot can be resumed after a process failure.
pub async fn begin(
    pool: &PgPool,
    books: &Registry,
    package: &Value,
    digest: &str,
    approval: &Value,
) -> Result<()> {
    let first = parse_date(string(package, "cutover_on")?)?;
    if first.day() != 1
        || records(package, "periods")?.last().and_then(Value::as_str)
            != Some(&Period::containing(first).previous().to_string())
        || !package["cutover_history"].is_object()
    {
        return Err("Die Übernahme benötigt den Vormonat, seine Abrechnungshistorie und einen Monatsanfang.".into());
    }
    for tar in records(package, "tariffs")? {
        let book = books
            .get(string(tar, "id")?)
            .ok_or("Preisbuch ist nicht installiert.")?;
        if book.hash() != string(tar, "sha256")? {
            return Err("Installiertes Preisbuch weicht vom freigegebenen Paket ab.".into());
        }
    }
    let mut tx = telco_service::provenance::begin(pool).await?;
    lock(&mut tx).await?;
    let fingerprint = crate::billing::sha256_hex(package);
    let existing: Option<(String, String, Value, Date)> =
        sqlx::query_as("SELECT digest,package_hash,approval,first_live FROM migration_cutover")
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((stored, hash, prior, day)) = existing {
        if stored != digest || hash != fingerprint || prior != *approval || day != first {
            return Err("Ziel gehört bereits zu einer anderen Freigabe.".into());
        }
        return Ok(());
    }
    let used: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM bills) OR EXISTS (SELECT FROM accounts)")
            .fetch_one(&mut *tx)
            .await?;
    if used {
        return Err("Die Erstübernahme benötigt einen leeren Abrechnungsbestand.".into());
    }
    check_counters(&mut tx, package, false).await?;
    sqlx::query(
        "INSERT INTO migration_cutover(singleton,digest,approval,first_live,package_hash) VALUES(true,$1,$2,$3,$4)",
    )
    .bind(digest)
    .bind(approval)
    .bind(first)
    .bind(fingerprint)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn check_projection(
    conn: &mut PgConnection,
    package: &Value,
    accounts: &BTreeMap<String, Uuid>,
    contracts: &BTreeMap<String, Uuid>,
    subs: &BTreeMap<String, Uuid>,
) -> Result<bool> {
    let present: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM accounts")
        .fetch_all(&mut *conn)
        .await?;
    if present.into_iter().collect::<BTreeSet<_>>() != accounts.values().copied().collect() {
        return Ok(false);
    }
    let sub_count: i64 = sqlx::query_scalar("SELECT count(*) FROM subscriptions")
        .fetch_one(&mut *conn)
        .await?;
    let contract_count: i64 = sqlx::query_scalar("SELECT count(*) FROM contracts")
        .fetch_one(&mut *conn)
        .await?;
    if usize::try_from(sub_count)? != subs.len()
        || usize::try_from(contract_count)? != contracts.len()
    {
        return Ok(false);
    }
    for c in records(package, "contracts")? {
        let id = mapped(contracts, string(c, "id")?)?;
        let found: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM contracts
            WHERE id=$1 AND billing_account_id=$2 AND start_on=$3 AND state=$4)",
        )
        .bind(id)
        .bind(mapped(accounts, string(c, "account")?)?)
        .bind(parse_date(string(c, "starts_on")?)?)
        .bind(string(&c["live"], "state")?)
        .fetch_one(&mut *conn)
        .await?;
        if !found {
            return Ok(false);
        }
    }
    for record in records(package, "subscriptions")? {
        let input: SubscriptionInput = serde_json::from_value(record["input"].clone())?;
        let sub = mapped(subs, &input.id)?;
        let contract = mapped(contracts, string(record, "contract")?)?;
        let projected: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM subscriptions
            WHERE id=$1 AND contract_id=$2 AND active_from IS NOT DISTINCT FROM $3
            AND ends_on IS NOT DISTINCT FROM $4 AND state=$5)",
        )
        .bind(sub)
        .bind(contract)
        .bind(input.active_from)
        .bind(input.ends_on)
        .bind(string(&record["live"], "state")?)
        .fetch_one(&mut *conn)
        .await?;
        if !projected {
            return Ok(false);
        }
        let actual: Vec<(String, String, Date, Option<Date>)> = sqlx::query_as(
            "SELECT plan,book_version,lower(valid),upper(valid) FROM plan_slices
             WHERE subscription_id=$1 ORDER BY lower(valid)",
        )
        .bind(sub)
        .fetch_all(&mut *conn)
        .await?;
        let mut slices = input.slices;
        slices.sort_by_key(|p| p.from);
        let expected = slices
            .into_iter()
            .map(|p| (p.plan, p.book_version, p.from, p.to));
        if actual.into_iter().ne(expected) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Install the last legacy cycle's actual advances and as-yet unbilled usage. A
/// matching contract projection and all number controls are required to open sealing.
pub async fn finish(
    pool: &PgPool,
    package: &Value,
    digest: &str,
    accounts: &BTreeMap<String, Uuid>,
    contracts: &BTreeMap<String, Uuid>,
    subscriptions: &BTreeMap<String, Uuid>,
    previous: &[BillCharge],
) -> Result<bool> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    lock(&mut tx).await?;
    let row: Option<(Date, bool)> =
        sqlx::query_as("SELECT first_live,ready FROM migration_cutover WHERE digest=$1 AND package_hash=$2 FOR UPDATE")
            .bind(digest)
            .bind(crate::billing::sha256_hex(package))
            .fetch_optional(&mut *tx)
            .await?;
    let (first, ready) = row.ok_or("Paket wurde nicht zur Übernahme freigegeben.")?;
    if ready {
        return Ok(true);
    }
    sqlx::query("LOCK TABLE accounts,contracts,subscriptions,plan_slices IN SHARE MODE")
        .execute(&mut *tx)
        .await?;
    if !check_projection(&mut tx, package, accounts, contracts, subscriptions).await? {
        return Ok(false);
    }
    for tariff in records(package, "tariffs")? {
        sqlx::query("INSERT INTO migration_tariffs(reference,sha256) VALUES($1,$2)")
            .bind(string(tariff, "id")?)
            .bind(string(tariff, "sha256")?)
            .execute(&mut *tx)
            .await?;
    }
    for account in accounts.values() {
        sqlx::query("INSERT INTO migration_accounts(account,first_live) VALUES($1,$2)")
            .bind(account)
            .bind(first)
            .execute(&mut *tx)
            .await?;
    }
    let period = Period::containing(first).previous();
    for charge in previous {
        if charge.month != period {
            return Err("Vormonatsgebühr außerhalb des Übernahmezeitraums.".into());
        }
        let mut target = charge.clone();
        let sub = mapped(subscriptions, &charge.subscription)?;
        target.subscription = sub.to_string();
        sqlx::query("INSERT INTO migration_charges(subscription,month,source_id,charge) VALUES($1,$2,$3,$4)")
            .bind(sub).bind(period.first_day()).bind(&charge.charge.id).bind(sqlx::types::Json(target)).execute(&mut *tx).await?;
    }
    for row in records(&package["cutover_history"], "usage")? {
        let usage: UsageInput = serde_json::from_value(row.clone())?;
        if !period.contains(usage.record.date) {
            return Err("Nutzung außerhalb des Übernahmezeitraums.".into());
        }
        crate::billing::store_call(
            &mut tx,
            first,
            &crate::billing::UsageIn {
                online_report: None,
                subscription: mapped(subscriptions, &usage.subscription)?,
                id: usage.record.id,
                kind: usage.record.kind,
                date: usage.record.date,
                quantity: usage.record.quantity,
            },
        )
        .await
        .map_err(|_| "Nutzungsnachweis kollidiert mit dem Zielbestand.")?;
    }
    check_counters(&mut tx, package, true).await?;
    sqlx::query("UPDATE migration_cutover SET ready=true, finished_by=session_user, finished_at=clock_timestamp() WHERE singleton")
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}
