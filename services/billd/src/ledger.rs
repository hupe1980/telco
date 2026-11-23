//! The ledger: `doubleentry` in its own schema, written only through booking drafts.

use std::str::FromStr;

use doubleentry::prelude::*;
use doubleentry::store::{Postgres, SqlOptions, SqlStore};
use serde::{Deserialize, Serialize};

/// The schema the ledger lives in; it holds nothing else.
pub const SCHEMA: &str = "ledger";

/// The ledger handle.
pub type Handle = Ledger<SqlStore<Postgres>>;

/// Revenue for telecommunication services.
pub const REVENUE: &str = "Income:Telecommunication";

/// The receivable account of a billing account.
pub fn receivable(account: uuid::Uuid) -> String {
    format!("Assets:Receivables:A{}", account.simple())
}

/// The VAT liability account of a rate, e.g. `Liabilities:VAT:R19`.
pub fn vat(rate: rust_decimal::Decimal) -> String {
    format!(
        "Liabilities:VAT:R{}",
        rate.normalize().to_string().replace('.', "_")
    )
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

fn options() -> SqlOptions {
    SqlOptions {
        schema: SCHEMA.to_owned(),
        // Posting is one pass at a time; a few connections are plenty.
        max_connections: 4,
        ..SqlOptions::default()
    }
}

/// Creates (or opens) the ledger as the owner, declares EUR and grants the runtime role
/// exactly the rights the ledger library lists.
pub async fn setup(owner_url: &str, runtime_role: &str, ledger_id: &str) -> Result<(), BoxError> {
    let store = SqlStore::postgres_with(owner_url, options()).await?;
    let grants = store.with_schema(SCHEMA)?;
    let ledger = Ledger::new(store, LedgerId::new(ledger_id)?).await?;
    if ledger.exponent(EUR).await?.is_none() {
        ledger.declare_currency(EUR, 2, date!("2000-01-01")).await?;
    }
    grants.grant_runtime(runtime_role).await?;
    Ok(())
}

/// Opens the ledger as the runtime role.
pub async fn open(url: &str, ledger_id: &str) -> Result<Handle, BoxError> {
    let store = SqlStore::postgres_with(url, options()).await?;
    Ok(Ledger::new(store, LedgerId::new(ledger_id)?)
        .await?
        .as_actor("billd"))
}

/// Debit or credit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Leg {
    /// Debit.
    Debit,
    /// Credit.
    Credit,
}

/// One posting of a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posting {
    /// The account path.
    pub account: String,
    /// Debit or credit.
    pub side: Leg,
    /// A positive amount with two decimals.
    pub amount: String,
}

/// What the seal hands to the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The idempotency key: the document number.
    pub key: String,
    /// The booking date.
    #[serde(with = "telco::period::date_str")]
    pub date: time::Date,
    /// `invoice` or `credit-note`.
    pub kind: String,
    /// The document's number.
    pub reference: String,
    /// The document's SHA-256, hex.
    pub sha256: String,
    /// The postings.
    pub postings: Vec<Posting>,
}

/// Why a draft was not booked.
#[derive(Debug)]
pub struct PostError {
    /// Whether a retry may succeed.
    pub transient: bool,
    /// What the ledger said.
    pub message: String,
}

fn kind_of(path: &str) -> AccountKind {
    if path.starts_with("Assets:") {
        AccountKind::Asset
    } else if path.starts_with("Liabilities:") {
        AccountKind::Liability
    } else {
        AccountKind::Income
    }
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    if s.len() != 64 {
        return None;
    }
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn fail(e: &Error) -> PostError {
    PostError {
        transient: e.is_transient(),
        message: e.to_string(),
    }
}

/// Books a draft: opens missing accounts and months, then records the entry. Replaying a
/// draft that is already booked is a no-op (the key is the entry's identity).
pub async fn post(ledger: &Handle, d: &Draft) -> Result<(), PostError> {
    let opened_on = date!("2000-01-01");
    for p in &d.postings {
        if ledger
            .account(p.account.as_str())
            .await
            .map_err(|e| fail(&e))?
            .is_none()
        {
            ledger
                .open(&p.account, kind_of(&p.account), opened_on)
                .await
                .map_err(|e| fail(&e))?;
        }
    }
    let periods = ledger.periods().await.map_err(|e| fail(&e))?;
    if !periods.iter().any(|p| p.start <= d.date && d.date <= p.end) {
        ledger
            .define_months(d.date.year(), 1..=12)
            .await
            .map_err(|e| fail(&e))?;
    }
    let mut entry = Entry::new(d.key.as_str(), d.date).kind(d.kind.as_str());
    for p in &d.postings {
        let amount = Amount::from_str(&p.amount).map_err(|e| PostError {
            transient: false,
            message: e.to_string(),
        })?;
        entry = match p.side {
            Leg::Debit => entry.debit(p.account.as_str(), amount, EUR),
            Leg::Credit => entry.credit(p.account.as_str(), amount, EUR),
        };
    }
    let mut document = Document::new(d.kind.as_str(), d.reference.as_str())
        .map_err(|e| PostError {
            transient: false,
            message: e.to_string(),
        })?
        .dated(d.date);
    if let Some(h) = hex32(&d.sha256) {
        document = document.with_sha256(h);
    }
    ledger
        .record(entry.document(document))
        .await
        .map_err(|e| fail(&e))?;
    Ok(())
}

/// The billing account's receivable: debits minus credits.
pub async fn balance(
    ledger: &Handle,
    account: uuid::Uuid,
) -> Result<rust_decimal::Decimal, PostError> {
    let path = receivable(account);
    if ledger
        .account(path.as_str())
        .await
        .map_err(|e| fail(&e))?
        .is_none()
    {
        return Ok(rust_decimal::Decimal::ZERO);
    }
    let b = ledger
        .balance(path.as_str(), EUR, &BalanceQuery::all())
        .await
        .map_err(|e| fail(&e))?;
    rust_decimal::Decimal::from_str(&b.net().to_string()).map_err(|e| PostError {
        transient: false,
        message: e.to_string(),
    })
}
