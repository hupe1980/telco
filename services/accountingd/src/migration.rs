//! Install the receivables from an approved legacy snapshot on an empty accounting estate.
use std::collections::{BTreeMap, BTreeSet};

use doubleentry::prelude::{BalanceQuery, EUR};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use telco_service::finance::{Draft, Leg, Posting, receivable};
use time::Date;
use uuid::Uuid;

use crate::{enqueue, flush_journal, ledger, write_lock};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Deserialize, Serialize)]
struct Finance {
    #[serde(with = "telco_core::period::date_str")]
    cutover_on: Date,
    open_items: Vec<Item>,
    opening_balances: Vec<Opening>,
}
#[derive(Deserialize, Serialize)]
struct Item {
    id: String,
    account: String,
    #[serde(with = "telco_core::money::dec_str")]
    amount: Decimal,
    dunning_level: u8,
}
#[derive(Deserialize, Serialize)]
struct Opening {
    account: String,
    #[serde(with = "telco_core::money::dec_str")]
    amount: Decimal,
    #[serde(with = "telco_core::money::dec_str")]
    residual: Decimal,
}

impl Finance {
    fn check(&self, accounts: &BTreeMap<String, Uuid>) -> Result<(), Error> {
        if self.cutover_on.year() < 2000 {
            return Err("Stichtag liegt vor Beginn des Journals.".into());
        }
        let mut totals = BTreeMap::new();
        let mut items = BTreeSet::new();
        let money = |d: Decimal| d == d.round_dp(2);
        for i in &self.open_items {
            if !items.insert(&i.id)
                || !accounts.contains_key(&i.account)
                || !money(i.amount)
                || (i.dunning_level > 0 && i.amount <= Decimal::ZERO)
            {
                return Err("Ungültiger offener Posten.".into());
            }
            let sum = totals.entry(&i.account).or_insert(Decimal::ZERO);
            *sum = sum.checked_add(i.amount).ok_or("Betrag zu groß.")?;
        }
        let mut seen = BTreeSet::new();
        for b in &self.opening_balances {
            if !seen.insert(&b.account)
                || !accounts.contains_key(&b.account)
                || !money(b.amount)
                || !money(b.residual)
                || totals
                    .get(&b.account)
                    .copied()
                    .unwrap_or_default()
                    .checked_add(b.residual)
                    != Some(b.amount)
            {
                return Err(
                    "Eröffnungssaldo stimmt nicht mit offenen Posten und Restbetrag überein."
                        .into(),
                );
            }
        }
        if seen.len() != accounts.len()
            || accounts.values().collect::<BTreeSet<_>>().len() != accounts.len()
        {
            return Err("Unvollständige oder mehrdeutige Kontenzuordnung.".into());
        }
        Ok(())
    }
}

async fn install(
    c: &mut PgConnection,
    finance: &Finance,
    accounts: &BTreeMap<String, Uuid>,
    digest: &str,
) -> Result<(), Error> {
    for (index, i) in finance.open_items.iter().enumerate() {
        let id = Uuid::now_v7();
        // The source format carries no bank reference. Issue a unique RF reference
        // for future payments and retain the legacy identifier on its mapping.
        let number = format!("OP-{:010}", index + 1);
        let rf = telco_core::document::rf_reference(&number)
            .map_err(|_| "Gläubigerreferenz ungültig.")?;
        sqlx::query(
            "INSERT INTO documents(id,account,number,gross,rf,booking) VALUES($1,$2,$3,$4,$5,$6)",
        )
        .bind(id)
        .bind(accounts[&i.account])
        .bind(number)
        .bind(i.amount)
        .bind(rf)
        .bind(json!({"kind":"opening-item","digest":digest}))
        .execute(&mut *c)
        .await?;
        sqlx::query(
            "INSERT INTO migration_open_items(source_id,document,dunning_level) VALUES($1,$2,$3)",
        )
        .bind(&i.id)
        .bind(id)
        .bind(i16::from(i.dunning_level))
        .execute(&mut *c)
        .await?;
    }
    for b in &finance.opening_balances {
        let account = accounts[&b.account];
        sqlx::query(
            "INSERT INTO migration_openings(source_id,account,amount,residual) VALUES($1,$2,$3,$4)",
        )
        .bind(&b.account)
        .bind(account)
        .bind(b.amount)
        .bind(b.residual)
        .execute(&mut *c)
        .await?;
        if b.amount.is_zero() {
            continue;
        }
        let (ar, offset) = if b.amount > Decimal::ZERO {
            (Leg::Debit, Leg::Credit)
        } else {
            (Leg::Credit, Leg::Debit)
        };
        let reference = format!("EB-{}", account.simple());
        let amount = format!("{:.2}", b.amount.abs());
        let draft = Draft {
            key: reference.clone(),
            reference,
            date: finance.cutover_on,
            kind: "opening-balance".into(),
            sha256: digest[7..].into(),
            postings: vec![
                Posting {
                    account: receivable(account),
                    side: ar,
                    amount: amount.clone(),
                },
                Posting {
                    account: "Equity:OpeningBalances".into(),
                    side: offset,
                    amount,
                },
            ],
        };
        enqueue(c, &draft).await?;
    }
    Ok(())
}

async fn destination(
    c: &mut PgConnection,
    ledger: &ledger::Handle,
    digest: &str,
) -> Result<Option<(Vec<u8>, bool)>, Error> {
    if !digest.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err("Ungültiger Paketprüfwert.".into());
    }
    ledger::verify_binding(c, ledger.id().as_str()).await?;
    if ledger.exponent(EUR).await? != Some(2) {
        return Err("Kein initialisiertes EUR-Journal.".into());
    }
    let receipt: Option<(String,Vec<u8>,bool)> = sqlx::query_as(
        "SELECT r.digest,r.fingerprint,c.digest IS NOT NULL FROM migration_receipt r LEFT JOIN migration_reconciled c USING(digest)"
    ).fetch_optional(&mut *c).await?;
    if let Some((stored, fingerprint, done)) = receipt {
        if stored != digest {
            return Err("Anderer Datenstand bereits übernommen.".into());
        }
        return Ok(Some((fingerprint, done)));
    }
    let used:bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM documents) OR EXISTS(SELECT FROM receipts) OR EXISTS(SELECT FROM postings)"
    ).fetch_one(c).await?;
    if used
        || !ledger
            .trial_balance(&BalanceQuery::all())
            .await?
            .rows()
            .is_empty()
    {
        return Err("Die Eröffnung erfordert einen leeren Buchungsbestand.".into());
    }
    Ok(None)
}

/// Verify the initialized destination before the coordinator begins any owning service.
pub async fn preflight(pool: &PgPool, ledger: &ledger::Handle, digest: &str) -> Result<(), Error> {
    let mut tx = write_lock(pool).await?;
    destination(&mut tx, ledger, digest).await?;
    tx.commit().await?;
    Ok(())
}

/// The deployment tool validates the complete package and its exact-byte digest before calling.
/// A receipt commits with every source mapping and opening draft. A second transaction
/// checks posted balances, including zero, before admitting ordinary accounting writes.
pub async fn apply(
    pool: &PgPool,
    ledger: &ledger::Handle,
    package: &Value,
    accounts: &BTreeMap<String, Uuid>,
    digest: &str,
) -> Result<(), Error> {
    let finance = Finance::deserialize(package).map_err(|_| "Ungültige Eröffnungsdaten.")?;
    finance.check(accounts)?;
    let fingerprint = Sha256::digest(serde_json::to_vec(&(&finance, accounts))?).to_vec();
    let mut tx = write_lock(pool).await?;
    if let Some((identity, done)) = destination(&mut tx, ledger, digest).await? {
        if identity != fingerprint {
            return Err("Andere Eröffnungsdaten oder Kontenzuordnung bereits übernommen.".into());
        }
        if done {
            tx.commit().await?;
            return Ok(());
        }
    } else {
        sqlx::query("INSERT INTO migration_receipt(digest,fingerprint) VALUES($1,$2)")
            .bind(digest)
            .bind(fingerprint)
            .execute(&mut *tx)
            .await?;
        install(&mut tx, &finance, accounts, digest).await?;
    }
    tx.commit().await?;
    flush_journal(pool, ledger).await.map_err(|e| e.code())?;
    let mut tx = write_lock(pool).await?;
    // A competing retry may already have released the estate to live payments.
    let done: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT FROM migration_reconciled WHERE digest=$1)")
            .bind(digest)
            .fetch_one(&mut *tx)
            .await?;
    if !done {
        for b in &finance.opening_balances {
            if ledger::balance(ledger, accounts[&b.account])
                .await
                .map_err(|_| "Journal nicht lesbar.")?
                != b.amount
            {
                return Err("Eröffnungsbetrag weicht vom Journalsaldo ab.".into());
            }
        }
        sqlx::query("INSERT INTO migration_reconciled(digest) VALUES($1)")
            .bind(digest)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
