//! billd's projection of contract facts: what it bills from.
//!
//! An event says *that* a customer, account, contract or subscription changed; [`apply`]
//! reads what it is *now* from the source and replaces the rows, reading any parent billd
//! does not hold yet. Order of events does not matter, a repeated event changes nothing,
//! and each row remembers the event that last wrote it. One subject is applied at a time
//! (an advisory lock), so two deliveries cannot interleave their reads and writes.

use serde::Deserialize;
use sqlx::{FromRow, PgConnection};
use telco_core::contract::{Salutation, Terms};
use telco_core::document::{Address, PaymentMethod, Recipient, mask_iban};
use telco_core::period::{date_str, opt_date_str};
use time::Date;
use uuid::Uuid;

use crate::source::{Kind, Source, Subject, Unavailable};

/// A billing account with its customer, as billd holds it.
#[derive(Debug, Clone, FromRow)]
pub struct Account {
    pub id: Uuid,
    pub customer_number: String,
    pub customer_id: Uuid,
    pub name: String,
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub country: String,
    pub consumer: bool,
    pub salutation: String,
    pub payment_terms_days: i32,
    pub vat_id: Option<String>,
    pub buyer_reference: Option<String>,
    pub peppol_id: Option<String>,
    pub invoice_email: Option<String>,
    pub payment_method: String,
    pub mandate_reference: Option<String>,
    pub mandate_signed_on: Option<Date>,
    pub iban_masked: Option<String>,
    pub source_event: String,
}

impl Account {
    /// The recipient a document prints.
    pub fn recipient(&self) -> Recipient {
        Recipient {
            name: self.name.clone(),
            address: Address {
                street: self.street.clone(),
                postcode: self.postcode.clone(),
                city: self.city.clone(),
                country: self.country.clone(),
            },
            consumer: self.consumer,
            salutation: Salutation::parse(&self.salutation).unwrap_or_default(),
            customer_number: self.customer_number.clone(),
            vat_id: self.vat_id.clone(),
            buyer_reference: self.buyer_reference.clone(),
            email: self.invoice_email.clone(),
        }
    }

    /// How the account pays, with the masked IBAN.
    pub fn payment(&self) -> PaymentMethod {
        match (
            self.payment_method.as_str(),
            &self.mandate_reference,
            self.mandate_signed_on,
            &self.iban_masked,
        ) {
            ("direct-debit", Some(mandate), Some(signed_on), Some(iban)) => {
                PaymentMethod::DirectDebit {
                    mandate: mandate.clone(),
                    signed_on,
                    iban: iban.clone(),
                }
            }
            _ => PaymentMethod::Transfer,
        }
    }
}

/// A contract as billd holds it.
#[derive(Debug, Clone, FromRow)]
pub struct Contract {
    pub id: Uuid,
    pub billing_account_id: Uuid,
    pub consumer: bool,
    pub start_on: Date,
    pub initial_months: i32,
    pub notice_months: i32,
    pub renews: bool,
    pub state: String,
    pub termination_effective_on: Option<Date>,
    pub ended_on: Option<Date>,
    pub source_event: String,
}

impl Contract {
    /// The contract's terms for the law functions.
    pub fn terms(&self) -> Terms {
        Terms {
            consumer: self.consumer,
            start: self.start_on,
            initial_months: u16::try_from(self.initial_months).unwrap_or(0),
            notice_months: u16::try_from(self.notice_months).unwrap_or(0),
            renews: self.renews,
        }
    }
}

// ---------------------------------------------------------------- the four reads

/// An erased customer reads without name and address (`null`): billd keeps them empty.
#[derive(Debug, Deserialize)]
struct CustomerRead {
    #[serde(default, deserialize_with = "erasable")]
    name: String,
    #[serde(default, deserialize_with = "erasable")]
    street: String,
    #[serde(default, deserialize_with = "erasable")]
    postcode: String,
    #[serde(default, deserialize_with = "erasable")]
    city: String,
    country: String,
    consumer: bool,
    salutation: String,
    #[serde(default, with = "opt_date_str")]
    erased_on: Option<Date>,
}

fn erasable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
struct AccountRead {
    id: Uuid,
    /// The customer number as the source prints it (`KD-000001`).
    number: String,
    customer_id: Uuid,
    payment_terms_days: i32,
    vat_id: Option<String>,
    buyer_reference: Option<String>,
    peppol_id: Option<String>,
    invoice_email: Option<String>,
    payment_method: String,
    mandate_reference: Option<String>,
    #[serde(default, with = "opt_date_str")]
    mandate_signed_on: Option<Date>,
    iban: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ContractRead {
    id: Uuid,
    billing_account_id: Uuid,
    consumer: bool,
    #[serde(with = "date_str")]
    start_on: Date,
    initial_months: i32,
    notice_months: i32,
    renews: bool,
    state: String,
    #[serde(default, with = "opt_date_str")]
    termination_effective_on: Option<Date>,
    #[serde(default, with = "opt_date_str")]
    ended_on: Option<Date>,
}

#[derive(Debug, Deserialize)]
struct PlanRead {
    plan: String,
    book_version: String,
    #[serde(with = "date_str")]
    from_on: Date,
    #[serde(default, with = "opt_date_str")]
    to_on: Option<Date>,
}

#[derive(Debug, Deserialize)]
struct SubscriptionRead {
    id: Uuid,
    contract_id: Uuid,
    product: String,
    state: String,
    #[serde(default, with = "opt_date_str")]
    active_from: Option<Date>,
    #[serde(default, with = "opt_date_str")]
    ends_on: Option<Date>,
    #[serde(default)]
    plans: Vec<PlanRead>,
}

/// The dated assignment used by bill composition and by an online grant.
#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct OnlineWindow {
    pub book: String,
    pub plan: String,
    pub start: Date,
    pub from_on: Date,
    pub through: Date,
}

/// A grant checks the current source as well as the local projection. Signed event
/// delivery can lag a restriction, termination or tariff change.
pub(crate) async fn current_online_window(
    source: &Source,
    account: Uuid,
    subscription: Uuid,
    day: Date,
) -> Result<Option<OnlineWindow>, Unavailable> {
    let Some(s) = source
        .read::<SubscriptionRead>(&Subject::new(Kind::Subscription, subscription))
        .await?
    else {
        return Ok(None);
    };
    let Some(start) = s.active_from.filter(|d| *d <= day) else {
        return Ok(None);
    };
    if s.id != subscription || s.state != "active" || s.ends_on.is_some_and(|d| d < day) {
        return Ok(None);
    }
    let Some(c) = source
        .read::<ContractRead>(&Subject::new(Kind::Contract, s.contract_id))
        .await?
    else {
        return Ok(None);
    };
    if c.id != s.contract_id
        || c.billing_account_id != account
        || c.state != "effective"
        || c.termination_effective_on.is_some_and(|d| d <= day)
    {
        return Ok(None);
    }
    let mut plans = s
        .plans
        .into_iter()
        .filter(|p| p.from_on <= day && p.to_on.is_none_or(|to| day < to));
    let Some(p) = plans.next() else {
        return Ok(None);
    };
    if plans.next().is_some() {
        return Ok(None);
    }
    let month = telco_core::Period::containing(day);
    let through = [
        s.ends_on,
        p.to_on.and_then(Date::previous_day),
        c.termination_effective_on.and_then(Date::previous_day),
    ]
    .into_iter()
    .flatten()
    .fold(month.last_day(), Date::min);
    Ok(Some(OnlineWindow {
        book: p.book_version,
        plan: p.plan,
        start,
        from_on: start.max(month.first_day()).max(p.from_on),
        through,
    }))
}

/// Why an apply could not finish.
#[derive(Debug)]
pub enum ApplyError {
    /// The source could not answer; retry later.
    Unavailable(Unavailable),
    /// The database refused.
    Database(sqlx::Error),
}

impl From<sqlx::Error> for ApplyError {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(e)
    }
}

impl From<Unavailable> for ApplyError {
    fn from(e: Unavailable) -> Self {
        Self::Unavailable(e)
    }
}

/// What an apply did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// Rows were replaced.
    Applied,
    /// The source no longer knows the subject; nothing changed.
    Gone,
}

/// Replaces the projection rows of `subject` from `source`, in `tx`, as caused by
/// `event`.
pub async fn apply(
    tx: &mut PgConnection,
    source: &Source,
    subject: &Subject,
    event: &str,
) -> Result<Applied, ApplyError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(subject.path())
        .execute(&mut *tx)
        .await?;
    let done = match subject.kind {
        Kind::Customer => customer(tx, source, subject.id, event).await?,
        Kind::BillingAccount => account(tx, source, subject.id, event).await?,
        Kind::Contract => contract(tx, source, subject.id, event).await?,
        Kind::Subscription => subscription(tx, source, subject.id, event).await?,
    };
    Ok(if done {
        Applied::Applied
    } else {
        Applied::Gone
    })
}

async fn exists(tx: &mut PgConnection, table: &'static str, id: Uuid) -> Result<bool, sqlx::Error> {
    let sql = match table {
        "accounts" => "SELECT EXISTS (SELECT 1 FROM accounts WHERE id = $1)",
        "contracts" => "SELECT EXISTS (SELECT 1 FROM contracts WHERE id = $1)",
        _ => "SELECT EXISTS (SELECT 1 FROM subscriptions WHERE id = $1)",
    };
    sqlx::query_scalar(sql).bind(id).fetch_one(tx).await
}

/// A customer changed: every account of it takes the new name, address and form of
/// address. Accounts billd does not hold yet arrive with their own event.
async fn customer(
    tx: &mut PgConnection,
    source: &Source,
    id: Uuid,
    event: &str,
) -> Result<bool, ApplyError> {
    let Some(c) = source
        .read::<CustomerRead>(&Subject::new(Kind::Customer, id))
        .await?
    else {
        return Ok(false);
    };
    sqlx::query(
        "UPDATE accounts SET name = $2, street = $3, postcode = $4, city = $5, country = $6,
         consumer = $7, salutation = $8, source_event = $9 WHERE customer_id = $1",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.street)
    .bind(&c.postcode)
    .bind(&c.city)
    .bind(&c.country)
    .bind(c.consumer)
    .bind(&c.salutation)
    .bind(event)
    .execute(&mut *tx)
    .await?;
    // The erasure cleared the accounts' payment details and invoice address at the
    // source too; sealed bills keep what they printed.
    if c.erased_on.is_some() {
        sqlx::query(
            "UPDATE accounts SET invoice_email = NULL, payment_method = 'transfer',
                mandate_reference = NULL, mandate_signed_on = NULL, iban_masked = NULL
             WHERE customer_id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    Ok(true)
}

async fn account(
    tx: &mut PgConnection,
    source: &Source,
    id: Uuid,
    event: &str,
) -> Result<bool, ApplyError> {
    let Some(a) = source
        .read::<AccountRead>(&Subject::new(Kind::BillingAccount, id))
        .await?
    else {
        return Ok(false);
    };
    let Some(c) = source
        .read::<CustomerRead>(&Subject::new(Kind::Customer, a.customer_id))
        .await?
    else {
        return Ok(false);
    };
    // Whatever the source sends, billd keeps no more than the bill prints.
    let iban = a.iban.as_deref().map(mask_iban);
    sqlx::query(
        "INSERT INTO accounts (id, customer_number, customer_id, name, street, postcode, city,
            country, consumer, salutation, payment_terms_days, vat_id, buyer_reference,
            peppol_id, invoice_email, payment_method, mandate_reference, mandate_signed_on,
            iban_masked, source_event)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                 $18, $19, $20)
         ON CONFLICT (id) DO UPDATE SET customer_number = EXCLUDED.customer_number,
            customer_id = EXCLUDED.customer_id, name = EXCLUDED.name,
            street = EXCLUDED.street, postcode = EXCLUDED.postcode, city = EXCLUDED.city,
            country = EXCLUDED.country, consumer = EXCLUDED.consumer,
            salutation = EXCLUDED.salutation, payment_terms_days = EXCLUDED.payment_terms_days,
            vat_id = EXCLUDED.vat_id, buyer_reference = EXCLUDED.buyer_reference,
            peppol_id = EXCLUDED.peppol_id, invoice_email = EXCLUDED.invoice_email,
            payment_method = EXCLUDED.payment_method,
            mandate_reference = EXCLUDED.mandate_reference,
            mandate_signed_on = EXCLUDED.mandate_signed_on, iban_masked = EXCLUDED.iban_masked,
            source_event = EXCLUDED.source_event",
    )
    .bind(a.id)
    .bind(&a.number)
    .bind(a.customer_id)
    .bind(&c.name)
    .bind(&c.street)
    .bind(&c.postcode)
    .bind(&c.city)
    .bind(&c.country)
    .bind(c.consumer)
    .bind(&c.salutation)
    .bind(a.payment_terms_days)
    .bind(&a.vat_id)
    .bind(&a.buyer_reference)
    .bind(&a.peppol_id)
    .bind(&a.invoice_email)
    .bind(&a.payment_method)
    .bind(&a.mandate_reference)
    .bind(a.mandate_signed_on)
    .bind(&iban)
    .bind(event)
    .execute(&mut *tx)
    .await?;
    Ok(true)
}

async fn contract(
    tx: &mut PgConnection,
    source: &Source,
    id: Uuid,
    event: &str,
) -> Result<bool, ApplyError> {
    let Some(c) = source
        .read::<ContractRead>(&Subject::new(Kind::Contract, id))
        .await?
    else {
        return Ok(false);
    };
    if !exists(tx, "accounts", c.billing_account_id).await?
        && !Box::pin(account(tx, source, c.billing_account_id, event)).await?
    {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO contracts (id, billing_account_id, consumer, start_on, initial_months,
            notice_months, renews, state, termination_effective_on, ended_on, source_event)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (id) DO UPDATE SET billing_account_id = EXCLUDED.billing_account_id,
            consumer = EXCLUDED.consumer, start_on = EXCLUDED.start_on,
            initial_months = EXCLUDED.initial_months, notice_months = EXCLUDED.notice_months,
            renews = EXCLUDED.renews, state = EXCLUDED.state,
            termination_effective_on = EXCLUDED.termination_effective_on,
            ended_on = EXCLUDED.ended_on, source_event = EXCLUDED.source_event",
    )
    .bind(c.id)
    .bind(c.billing_account_id)
    .bind(c.consumer)
    .bind(c.start_on)
    .bind(c.initial_months)
    .bind(c.notice_months)
    .bind(c.renews)
    .bind(&c.state)
    .bind(c.termination_effective_on)
    .bind(c.ended_on)
    .bind(event)
    .execute(&mut *tx)
    .await?;
    Ok(true)
}

async fn subscription(
    tx: &mut PgConnection,
    source: &Source,
    id: Uuid,
    event: &str,
) -> Result<bool, ApplyError> {
    let Some(s) = source
        .read::<SubscriptionRead>(&Subject::new(Kind::Subscription, id))
        .await?
    else {
        return Ok(false);
    };
    if !exists(tx, "contracts", s.contract_id).await?
        && !Box::pin(contract(tx, source, s.contract_id, event)).await?
    {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO subscriptions (id, contract_id, product, state, active_from, ends_on, source_event)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (id) DO UPDATE SET contract_id = EXCLUDED.contract_id,
            product = EXCLUDED.product, state = EXCLUDED.state,
            active_from = EXCLUDED.active_from, ends_on = EXCLUDED.ends_on,
            source_event = EXCLUDED.source_event",
    )
    .bind(s.id)
    .bind(s.contract_id)
    .bind(&s.product)
    .bind(&s.state)
    .bind(s.active_from)
    .bind(s.ends_on)
    .bind(event)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM plan_slices WHERE subscription_id = $1")
        .bind(s.id)
        .execute(&mut *tx)
        .await?;
    for p in &s.plans {
        sqlx::query(
            "INSERT INTO plan_slices (subscription_id, plan, book_version, valid)
             VALUES ($1, $2, $3, daterange($4, $5, '[)'))",
        )
        .bind(s.id)
        .bind(&p.plan)
        .bind(&p.book_version)
        .bind(p.from_on)
        .bind(p.to_on)
        .execute(&mut *tx)
        .await?;
    }
    Ok(true)
}
