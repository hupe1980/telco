//! Import a rehearsed source estate into an empty contract service. The regular store
//! writes customers, accounts, terms and their typed events in the receipt transaction.
mod types;

use crate::{lifecycle, store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use std::collections::BTreeMap;
use telco_core::{contract::Transition, document::Issuer};
use telco_events::{contract as event_contract, subscription};
use telco_service::facts::{Change, Payload, record};
use time::Date;
use types::{AccountData, Contract, ContractData, Mandate, Source, Subscription};
use uuid::Uuid;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Stable mappings for the service-owned records. The same snapshot returns the
/// same target IDs on redelivery.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mapping {
    pub customers: BTreeMap<String, Uuid>,
    pub accounts: BTreeMap<String, Uuid>,
    pub contracts: BTreeMap<String, Uuid>,
    pub subscriptions: BTreeMap<String, Uuid>,
}

/// Validate the live operating details before placing the target on hold.
pub fn validate_live(package: &Value) -> Result<(), Error> {
    Source::parse(package).map(drop)
}

/// Read-only readiness check. A concurrent change can still cause the real apply
/// to fail; the commit path repeats the target check under a write lock.
pub async fn preflight(
    pool: &PgPool,
    issuer: &Issuer,
    today: Date,
    package: &Value,
    digest: &str,
) -> Result<(), Error> {
    let source = Source::parse(package)?;
    ready(&source, issuer, today, digest)?;
    let hash = Sha256::digest(serde_json::to_vec(package)?);
    let existing: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT digest,content_hash FROM migration_receipts WHERE singleton")
            .fetch_optional(pool)
            .await
            .map_err(|_| "Vertragsbestand kann nicht geprüft werden.")?;
    if let Some((previous, content)) = existing {
        if previous != digest || content != hash.as_slice() {
            return Err("Ein anderes Migrationspaket wurde bereits übernommen.".into());
        }
    } else if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM customers) OR EXISTS(SELECT FROM events)",
    )
    .fetch_one(pool)
    .await
    .map_err(|_| "Vertragsbestand kann nicht geprüft werden.")?
    {
        return Err("Der Vertragsbestand muss vor der Erstübernahme leer sein.".into());
    }
    Ok(())
}

fn ready(source: &Source, issuer: &Issuer, today: Date, digest: &str) -> Result<(), Error> {
    if today < source.cutover_on
        || !digest.strip_prefix("sha256:").is_some_and(|d| {
            d.len() == 64
                && d.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return Err("Stichtag oder Paketprüfsumme ungültig.".into());
    }
    let mandates: BTreeMap<_, _> = source.mandates.iter().map(|m| (&m.id, m)).collect();
    for a in &source.accounts {
        let live = &a.live;
        live.new_account(Uuid::nil(), &mandates)
            .check_payment(issuer)
            .map_err(|e| e.code())?;
        if live.invoice_email.as_ref().is_some_and(|mail| {
            let mut p = mail.split('@');
            let a = p.next().unwrap_or_default();
            let d = p.next().unwrap_or_default();
            a.is_empty()
                || p.next().is_some()
                || !d
                    .split_once('.')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
                || mail.chars().any(char::is_whitespace)
        }) {
            return Err("Rechnungsadresse ungültig.".into());
        }
    }
    Ok(())
}

/// Apply one fully validated package; the caller binds `digest` to the original
/// package bytes and coordinates the billing hold. Receipt, mappings and events
/// commit together. A conflicting import cannot claim the same estate.
pub async fn apply(
    pool: &PgPool,
    issuer: &Issuer,
    today: Date,
    package: &Value,
    digest: &str,
) -> Result<Mapping, Error> {
    let source = Source::parse(package)?;
    ready(&source, issuer, today, digest)?;
    let hash = Sha256::digest(serde_json::to_vec(package)?);
    import(pool, issuer, today, source, digest, hash.as_slice())
        .await
        .map_err(|e| {
            if e.is::<sqlx::Error>() {
                "Vertragsübernahme in der Datenbank fehlgeschlagen.".into()
            } else {
                e
            }
        })
}

async fn import(
    pool: &PgPool,
    issuer: &Issuer,
    today: Date,
    source: Source,
    digest: &str,
    hash: &[u8],
) -> Result<Mapping, Error> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    // Serializes the first import with both another importer and ordinary signups.
    sqlx::query("LOCK TABLE customers IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let existing: Option<(String, Vec<u8>, sqlx::types::Json<Mapping>)> = sqlx::query_as(
        "SELECT digest,content_hash,mappings FROM migration_receipts WHERE singleton",
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((old, content_hash, mapping)) = existing {
        if old != digest || content_hash != hash {
            return Err("Ein anderes Migrationspaket wurde bereits übernommen.".into());
        }
        tx.commit().await?;
        return Ok(mapping.0);
    }
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM customers) OR EXISTS(SELECT FROM events)",
    )
    .fetch_one(&mut *tx)
    .await?
    {
        return Err("Der Vertragsbestand muss vor der Erstübernahme leer sein.".into());
    }
    let mut mapping = Mapping::default();
    for c in source.customers {
        let customer = store::create_customer_in(&mut tx, today, "migration", c.live)
            .await
            .map_err(|e| e.code())?;
        mapping.customers.insert(c.id, customer.id);
    }
    let mandates: BTreeMap<_, _> = source.mandates.iter().map(|m| (&m.id, m)).collect();
    let mut owners = BTreeMap::new();
    for a in source.accounts {
        let customer = mapping.customers[&a.customer];
        let account = store::create_account_in(
            &mut tx,
            today,
            "migration",
            issuer,
            a.live.new_account(customer, &mandates),
        )
        .await
        .map_err(|e| e.code())?;
        owners.insert(a.id.clone(), customer);
        mapping.accounts.insert(a.id, account.id);
    }
    for m in &source.mandates {
        sqlx::query("INSERT INTO migration_mandates(source_id,account,reference,signed_on,sequence) VALUES($1,$2,$3,$4,$5)")
            .bind(&m.id).bind(mapping.accounts[&m.account]).bind(&m.reference).bind(m.signed_on).bind(&m.sequence).execute(&mut *tx).await?;
    }
    for c in &source.contracts {
        let id = create_contract(
            &mut tx,
            today,
            c,
            owners[&c.account],
            mapping.accounts[&c.account],
        )
        .await?;
        mapping.contracts.insert(c.id.clone(), id);
    }
    for s in source.subscriptions {
        let contract = mapping.contracts[&s.contract];
        let key = s.input.id.clone();
        let id = create_subscription(&mut tx, today, s, contract).await?;
        mapping.subscriptions.insert(key, id);
    }
    for c in source.contracts {
        let id = mapping.contracts[&c.id];
        if let Some(end) = c.ends_on {
            finish_contract(&mut tx, today, id, end, c.live).await?;
        } else if let Some(on) = c.live.voided_on {
            sqlx::query("UPDATE contracts SET state='voided' WHERE id=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            fact(
                &mut tx,
                today,
                on,
                format!("contract/{id}"),
                "contract-voided",
                Payload::of(&event_contract::Voided {
                    id,
                    state: "voided".into(),
                }),
            )
            .await?;
            lifecycle::product(&mut tx, today, id, lifecycle::Product::Cancelled, on, None).await?;
        }
    }
    sqlx::query("INSERT INTO migration_receipts(singleton,digest,content_hash,applied_on,mappings,source,snapshot) VALUES(true,$1,$2,$3,$4,$5,$6)")
        .bind(digest).bind(hash).bind(today).bind(sqlx::types::Json(&mapping)).bind(&source.estate).bind(&source.snapshot).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(mapping)
}

impl AccountData {
    fn new_account(
        &self,
        customer: Uuid,
        mandates: &BTreeMap<&String, &Mandate>,
    ) -> store::NewAccount {
        let selected = self.mandate.as_ref().and_then(|id| mandates.get(id));
        store::NewAccount {
            customer,
            parent: None,
            payment_terms_days: Some(self.payment_terms_days),
            vat_id: self.vat_id.clone(),
            buyer_reference: self.buyer_reference.clone(),
            peppol_id: self.peppol_id.clone(),
            invoice_email: self.invoice_email.clone(),
            payment_method: self.payment_method,
            mandate_reference: selected.map(|m| m.reference.clone()),
            mandate_signed_on: selected.map(|m| m.signed_on),
            iban: self.iban.clone(),
        }
    }
}

async fn create_contract(
    tx: &mut PgConnection,
    today: Date,
    c: &Contract,
    customer: Uuid,
    account: Uuid,
) -> Result<Uuid, Error> {
    let live = &c.live;
    let n = store::NewContract {
        customer,
        billing_account: account,
        start: c.starts_on,
        initial_months: live.initial_months,
        notice_months: live.notice_months,
        renews: live.renews,
        summary_before_conclusion: live.summary_before_conclusion,
        bundle_code: live.bundle_code.clone(),
    };
    let contract = store::create_contract_in(tx, today, "migration", n)
        .await
        .map_err(|e| e.code())?;
    if let Some(on) = live.approved_on {
        store::approve_in(
            tx,
            today,
            "migration",
            contract.id,
            store::Approval { approved_on: on },
        )
        .await
        .map_err(|e| e.code())?;
    }
    Ok(contract.id)
}

async fn create_subscription(
    tx: &mut PgConnection,
    today: Date,
    mut s: Subscription,
    contract: Uuid,
) -> Result<Uuid, Error> {
    s.input.slices.sort_by_key(|p| p.from);
    let first = s.input.slices.first().ok_or("Tarifzuordnung fehlt.")?;
    let created = store::create_subscription_in(
        tx,
        today,
        "migration",
        contract,
        store::NewSubscription {
            product: s.live.product,
            plan: first.plan.clone(),
            book_version: first.book_version.clone(),
            term_months: None,
            term_extension_consent: false,
        },
    )
    .await
    .map_err(|e| e.code())?;
    let id = created.subscription.id;
    // Ordinary creation starts the assignment today. Replace that single provisional
    // interval, inside this transaction, with the dated source history.
    sqlx::query("DELETE FROM plan_assignments WHERE subscription_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for slice in s.input.slices {
        sqlx::query("INSERT INTO plan_assignments(subscription_id,plan,book_version,valid) VALUES($1,$2,$3,daterange($4,$5,'[)'))")
            .bind(id).bind(&slice.plan).bind(&slice.book_version).bind(slice.from).bind(slice.to).execute(&mut *tx).await?;
        fact(
            tx,
            today,
            slice.from,
            format!("subscription/{id}"),
            "plan-changed",
            Payload::of(&subscription::PlanChanged {
                id,
                plan: slice.plan,
                book_version: slice.book_version,
            }),
        )
        .await?;
    }
    sqlx::query("UPDATE subscriptions SET term_months=$2,ends_on=$3 WHERE id=$1")
        .bind(id)
        .bind(s.live.term_months.map(i32::from))
        .bind(s.input.ends_on)
        .execute(&mut *tx)
        .await?;
    if let Some(on) = s.input.active_from {
        store::step_in(tx, today, id, Transition::Activate, on, "migration")
            .await
            .map_err(|e| e.code())?;
    }
    match s.live.state.as_str() {
        "restricted" => {
            store::step_in(
                tx,
                today,
                id,
                Transition::Restrict,
                s.live.state_on.ok_or("Sperrdatum fehlt.")?,
                "migration",
            )
            .await
            .map_err(|e| e.code())?;
        }
        "voided" => {
            store::step_in(
                tx,
                today,
                id,
                Transition::Void,
                s.live.state_on.ok_or("Aufhebungsdatum fehlt.")?,
                "migration",
            )
            .await
            .map_err(|e| e.code())?;
        }
        "terminating" | "ended" => {
            let end = s.input.ends_on.ok_or("Anschlussende fehlt.")?;
            store::step_in(tx, today, id, Transition::Terminate, end, "migration")
                .await
                .map_err(|e| e.code())?;
            if s.live.state == "ended" {
                store::step_in(tx, today, id, Transition::End, end, "migration")
                    .await
                    .map_err(|e| e.code())?;
            }
        }
        _ => {}
    }
    Ok(id)
}

async fn finish_contract(
    tx: &mut PgConnection,
    today: Date,
    id: Uuid,
    end: Date,
    live: ContractData,
) -> Result<(), Error> {
    if let Some(received) = live.termination_received_on {
        let basis = serde_json::to_value(live.termination_basis)?
            .as_str()
            .ok_or("Kündigungsgrund fehlt.")?
            .to_owned();
        sqlx::query("UPDATE contracts SET termination_received_on=$2,termination_effective_on=$3,termination_basis=$4 WHERE id=$1")
            .bind(id).bind(received).bind(end).bind(&basis).execute(&mut *tx).await?;
        let rule = live.termination_rule.clone();
        fact(
            tx,
            today,
            end,
            format!("contract/{id}"),
            "termination-received",
            Payload::of(&event_contract::TerminationReceived {
                id,
                effective_on: end,
                basis,
                rule: live.termination_rule,
            }),
        )
        .await?;
        let state = lifecycle::Product::PendingTerminate;
        lifecycle::product(tx, today, id, state, end, rule.as_deref()).await?;
    }
    if live.state == "ended" {
        sqlx::query("UPDATE contracts SET state='ended',ended_on=$2 WHERE id=$1")
            .bind(id)
            .bind(end)
            .execute(&mut *tx)
            .await?;
        fact(
            tx,
            today,
            end,
            format!("contract/{id}"),
            "contract-ended",
            Payload::of(&event_contract::Ended { id, ended_on: end }),
        )
        .await?;
        lifecycle::product(tx, today, id, lifecycle::Product::Terminated, end, None).await?;
    }
    Ok(())
}

async fn fact(
    tx: &mut PgConnection,
    today: Date,
    on: Date,
    subject: String,
    kind: &'static str,
    event: Payload,
) -> Result<(), Error> {
    record(
        tx,
        Change {
            subject,
            kind,
            event,
            business_date: today,
            effective_on: Some(on),
            actor: "migration",
            dedup: None,
        },
    )
    .await?;
    Ok(())
}
