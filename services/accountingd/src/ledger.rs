//! The ledger: `doubleentry` in its own schema, written only through booking drafts.

use sqlx::{Connection, PgConnection};
use std::str::FromStr;

use doubleentry::prelude::*;
use doubleentry::store::{Postgres, SqlOptions, SqlStore};
use telco_service::finance::{Draft, Leg, receivable};

/// The schema the ledger lives in; it holds nothing else.
pub const SCHEMA: &str = "ledger";

/// The ledger handle.
pub type Handle = Ledger<SqlStore<Postgres>>;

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
    let id = LedgerId::new(ledger_id)?;
    let mut connection = PgConnection::connect(owner_url).await?;
    let mut tx = connection.begin().await?;
    sqlx::query("INSERT INTO accountingd.journal_binding(ledger_id) VALUES($1) ON CONFLICT(singleton) DO NOTHING")
        .bind(ledger_id).execute(&mut *tx).await?;
    verify_binding(&mut tx, ledger_id).await?;
    let store = SqlStore::postgres_with(owner_url, options()).await?;
    let grants = store.with_schema(SCHEMA)?;
    let ledger = Ledger::new(store, id).await?;
    if ledger.exponent(EUR).await?.is_none() {
        ledger.declare_currency(EUR, 2, date!("2000-01-01")).await?;
    }
    grants.grant_runtime(runtime_role).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn verify_binding(c: &mut PgConnection, ledger_id: &str) -> Result<(), BoxError> {
    let matches: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM accountingd.journal_binding WHERE ledger_id=$1)",
    )
    .bind(ledger_id)
    .fetch_one(c)
    .await?;
    if !matches {
        return Err("Journal stimmt nicht mit der eingerichteten Buchhaltung überein.".into());
    }
    Ok(())
}

/// Opens the ledger as the runtime role after checking its configured identity.
pub async fn open(url: &str, ledger_id: &str) -> Result<Handle, BoxError> {
    let mut connection = PgConnection::connect(url).await?;
    verify_binding(&mut connection, ledger_id).await?;
    let store = SqlStore::postgres_with(url, options()).await?;
    Ok(Ledger::new(store, LedgerId::new(ledger_id)?)
        .await?
        .as_actor("accountingd"))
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
    } else if path.starts_with("Equity:") {
        AccountKind::Equity
    } else if path.starts_with("Expenses:") {
        AccountKind::Expense
    } else {
        AccountKind::Income
    }
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    if s.len() != 64 || !s.is_ascii() {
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

pub(crate) fn build_entry(d: &Draft) -> Result<Entry, PostError> {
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
    Ok(entry.document(document))
}

/// Books a draft: opens missing accounts and months, then records the entry. Replaying a
/// draft that is already booked is a no-op (the key is the entry's identity).
pub async fn post(ledger: &Handle, d: &Draft) -> Result<EntryId, PostError> {
    let entry = build_entry(d)?;
    // Recording validates the accounts and accounting period atomically. Read and
    // initialize master data only when the journal reports that it is missing.
    match ledger.record(entry.clone()).await {
        Ok(recorded) => return Ok(recorded.id),
        Err(Error::Rejected(Rejection::NoPeriod { .. } | Rejection::UnknownAccount { .. })) => {}
        Err(e) => return Err(fail(&e)),
    }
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
    ledger
        .record(entry)
        .await
        .map(|recorded| recorded.id)
        .map_err(|e| fail(&e))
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
