//! The store: every state change commits together with its fact and its event, every
//! query binds its parameters, and the database — not the code — refuses overlaps.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection, PgPool};
use telco_core::contract::{self, SubscriptionState, Terms, Transition};
use telco_core::period::{date_str, opt_date_str};
use telco_core::rules;
use time::Date;
use uuid::Uuid;

use crate::lifecycle;
use crate::problem::Problem;

use telco_events::{billing_account, contract as event_contract, customer, subscription};
pub use telco_service::facts::{Change, Payload, record};

fn api_change(subject: String, kind: &'static str, today: Date, event: Payload) -> Change<'static> {
    change("api", subject, kind, today, event)
}

fn change(
    actor: &'static str,
    subject: String,
    kind: &'static str,
    today: Date,
    event: Payload,
) -> Change<'static> {
    Change {
        subject,
        kind,
        event,
        business_date: today,
        effective_on: None,
        actor,
        dedup: None,
    }
}

// ---------------------------------------------------------------- customers

/// A customer. Name and address are `None` once the customer is erased (`erased_on`).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Customer {
    pub id: Uuid,
    pub name: Option<String>,
    pub street: Option<String>,
    pub postcode: Option<String>,
    pub city: Option<String>,
    pub country: String,
    pub consumer: bool,
    pub salutation: String,
    #[serde(with = "date_str")]
    pub created_on: Date,
    #[serde(with = "opt_date_str")]
    pub erased_on: Option<Date>,
}

/// A new customer.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCustomer {
    pub name: String,
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub country: Option<String>,
    pub consumer: bool,
    pub salutation: String,
}

pub async fn create_customer(
    pool: &PgPool,
    today: Date,
    n: NewCustomer,
) -> Result<Customer, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let out = create_customer_in(&mut tx, today, "api", n).await?;
    tx.commit().await?;
    Ok(out)
}

/// [`create_customer`] inside the caller's transaction.
pub async fn create_customer_in(
    tx: &mut PgConnection,
    today: Date,
    actor: &'static str,
    n: NewCustomer,
) -> Result<Customer, Problem> {
    let c: Customer = sqlx::query_as(
        "INSERT INTO customers (id, name, street, postcode, city, country, consumer, salutation, created_on)
         VALUES ($1, $2, $3, $4, $5, COALESCE($6, 'DE'), $7, $8, $9) RETURNING *",
    )
    .bind(Uuid::now_v7())
    .bind(&n.name)
    .bind(&n.street)
    .bind(&n.postcode)
    .bind(&n.city)
    .bind(&n.country)
    .bind(n.consumer)
    .bind(&n.salutation)
    .bind(today)
    .fetch_one(&mut *tx)
    .await?;
    record(
        &mut *tx,
        change(
            actor,
            format!("customer/{}", c.id),
            "customer-created",
            today,
            Payload::of(&customer::Created { id: c.id }),
        ),
    )
    .await?;
    Ok(c)
}

pub async fn customer(pool: &PgPool, id: Uuid) -> Result<Customer, Problem> {
    sqlx::query_as("SELECT * FROM customers WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| Problem::not_found("customer"))
}

// ---------------------------------------------------------------- billing accounts

/// A billing account, the sub-ledger key. Answers carry the IBAN masked.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct BillingAccount {
    pub id: Uuid,
    #[serde(serialize_with = "customer_number")]
    pub number: i64,
    pub customer_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub payment_terms_days: i32,
    pub vat_id: Option<String>,
    pub buyer_reference: Option<String>,
    pub peppol_id: Option<String>,
    pub invoice_email: Option<String>,
    pub payment_method: String,
    pub mandate_reference: Option<String>,
    #[serde(with = "telco_core::period::opt_date_str")]
    pub mandate_signed_on: Option<Date>,
    #[serde(serialize_with = "masked")]
    pub iban: Option<String>,
    #[serde(with = "date_str")]
    pub created_on: Date,
}

/// The customer number as printed: `KD-000001`.
pub fn customer_number_of(n: i64) -> String {
    format!("KD-{n:06}")
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's serialize_with passes a reference"
)]
fn customer_number<S: serde::Serializer>(n: &i64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&customer_number_of(*n))
}

#[allow(
    clippy::ref_option,
    reason = "serde's serialize_with passes a reference"
)]
fn masked<S: serde::Serializer>(iban: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match iban {
        Some(i) => s.serialize_str(&telco_core::document::mask_iban(i)),
        None => s.serialize_none(),
    }
}

impl BillingAccount {
    /// How the account pays, as the document builder takes it.
    pub fn payment(&self) -> telco_core::document::PaymentMethod {
        match (
            self.payment_method.as_str(),
            &self.mandate_reference,
            self.mandate_signed_on,
            &self.iban,
        ) {
            ("direct-debit", Some(mandate), Some(signed_on), Some(iban)) => {
                telco_core::document::PaymentMethod::DirectDebit {
                    mandate: mandate.clone(),
                    signed_on,
                    iban: iban.clone(),
                }
            }
            _ => telco_core::document::PaymentMethod::Transfer,
        }
    }
}

/// How a new account pays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewPaymentMethod {
    /// Transfer, the default.
    #[default]
    Transfer,
    /// SEPA direct debit: needs mandate reference, signature date and IBAN.
    DirectDebit,
}

/// A new billing account.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAccount {
    pub customer: Uuid,
    pub payment_terms_days: Option<i32>,
    pub vat_id: Option<String>,
    pub buyer_reference: Option<String>,
    pub peppol_id: Option<String>,
    pub parent: Option<Uuid>,
    pub invoice_email: Option<String>,
    #[serde(default)]
    pub payment_method: NewPaymentMethod,
    pub mandate_reference: Option<String>,
    #[serde(default, with = "telco_core::period::opt_date_str")]
    pub mandate_signed_on: Option<Date>,
    pub iban: Option<String>,
}

impl NewAccount {
    /// Checks the payment fields and returns the IBAN in its compact form.
    pub(crate) fn check_payment(
        &self,
        issuer: &telco_core::document::Issuer,
    ) -> Result<Option<String>, Problem> {
        let iban = self.iban.as_deref().map(|i| {
            i.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_uppercase()
        });
        if let Some(i) = &iban
            && telco_core::document::check_iban(i).is_err()
        {
            return Err(Problem::invalid(
                "account.invalid-iban",
                "the IBAN fails its check digits or national format",
            ));
        }
        if self.payment_method == NewPaymentMethod::DirectDebit {
            let (Some(mandate), Some(signed_on), Some(iban)) =
                (&self.mandate_reference, self.mandate_signed_on, &iban)
            else {
                return Err(Problem::invalid(
                    "account.mandate-incomplete",
                    "a direct debit needs mandate_reference, mandate_signed_on and iban",
                ));
            };
            telco_core::document::PaymentMethod::DirectDebit {
                mandate: mandate.clone(),
                signed_on,
                iban: iban.clone(),
            }
            .validate()
            .map_err(|r| Problem::invalid("account.mandate-incomplete", r.message))?;
            if issuer.creditor_id.is_none() {
                return Err(Problem::conflict(
                    "account.no-creditor-id",
                    "the operator has no SEPA creditor identifier, so it cannot collect by direct debit",
                ));
            }
        }
        if let Some(e) = &self.invoice_email
            && (!e.contains('@') || e.chars().any(char::is_whitespace))
        {
            return Err(Problem::invalid(
                "request.invalid",
                "invoice_email is not an email address",
            ));
        }
        Ok(iban)
    }
}

pub async fn create_account(
    pool: &PgPool,
    today: Date,
    issuer: &telco_core::document::Issuer,
    n: NewAccount,
) -> Result<BillingAccount, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let out = create_account_in(&mut tx, today, "api", issuer, n).await?;
    tx.commit().await?;
    Ok(out)
}

/// [`create_account`] inside the caller's transaction.
pub async fn create_account_in(
    tx: &mut PgConnection,
    today: Date,
    actor: &'static str,
    issuer: &telco_core::document::Issuer,
    n: NewAccount,
) -> Result<BillingAccount, Problem> {
    let iban = n.check_payment(issuer)?;
    customer_exists(&mut *tx, n.customer).await?;
    if let Some(parent) = n.parent {
        let owner: Option<Uuid> =
            sqlx::query_scalar("SELECT customer_id FROM billing_accounts WHERE id = $1")
                .bind(parent)
                .fetch_optional(&mut *tx)
                .await?;
        if owner != Some(n.customer) {
            return Err(Problem::invalid(
                "account.parent-mismatch",
                "the parent account must exist and belong to the same customer",
            ));
        }
    }
    let a: BillingAccount = sqlx::query_as(
        "INSERT INTO billing_accounts (id, customer_id, parent_id, payment_terms_days, vat_id, buyer_reference, peppol_id, created_on,
                                             invoice_email, payment_method, mandate_reference, mandate_signed_on, iban)
         VALUES ($1, $2, $3, COALESCE($4, 14), $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING *",
    )
    .bind(Uuid::now_v7())
    .bind(n.customer)
    .bind(n.parent)
    .bind(n.payment_terms_days)
    .bind(&n.vat_id)
    .bind(&n.buyer_reference)
    .bind(&n.peppol_id)
    .bind(today)
    .bind(&n.invoice_email)
    .bind(match n.payment_method {
        NewPaymentMethod::Transfer => "transfer",
        NewPaymentMethod::DirectDebit => "direct-debit",
    })
    .bind(&n.mandate_reference)
    .bind(n.mandate_signed_on)
    .bind(&iban)
    .fetch_one(&mut *tx)
    .await?;
    record(
        &mut *tx,
        change(
            actor,
            format!("billing-account/{}", a.id),
            "billing-account-created",
            today,
            Payload::of(&billing_account::Created {
                id: a.id,
                customer: a.customer_id,
            }),
        ),
    )
    .await?;
    Ok(a)
}

pub async fn account(pool: &PgPool, id: Uuid) -> Result<BillingAccount, Problem> {
    sqlx::query_as("SELECT * FROM billing_accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| Problem::not_found("billing account"))
}

async fn customer_exists(conn: &mut PgConnection, id: Uuid) -> Result<bool, Problem> {
    let consumer: Option<bool> = sqlx::query_scalar("SELECT consumer FROM customers WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    consumer.ok_or_else(|| Problem::invalid("request.invalid", "the customer does not exist"))
}

// ---------------------------------------------------------------- contracts

/// A contract row.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Contract {
    pub id: Uuid,
    pub customer_id: Uuid,
    pub billing_account_id: Uuid,
    pub consumer: bool,
    #[serde(with = "date_str")]
    pub start_on: Date,
    pub initial_months: i32,
    pub notice_months: i32,
    pub renews: bool,
    pub bundle_code: Option<String>,
    pub summary_before_conclusion: bool,
    #[serde(with = "opt_date_str")]
    pub approved_on: Option<Date>,
    pub state: String,
    #[serde(with = "opt_date_str")]
    pub termination_received_on: Option<Date>,
    #[serde(with = "opt_date_str")]
    pub termination_effective_on: Option<Date>,
    pub termination_basis: Option<String>,
    #[serde(with = "opt_date_str")]
    pub ended_on: Option<Date>,
    #[serde(with = "date_str")]
    pub created_on: Date,
    /// The seller's order, when the contract came through `POST /signups`.
    pub order_reference: Option<String>,
    /// The day the seller concluded it.
    #[serde(with = "opt_date_str")]
    pub concluded_on: Option<Date>,
    /// The last day a withdrawal is in time, as the seller carried it [BGB § 356].
    #[serde(with = "opt_date_str")]
    pub withdrawal_deadline: Option<Date>,
    /// The head of the seller's evidence chain.
    pub evidence_digest: Option<String>,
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

/// A contract with the dates the law derives from it.
#[derive(Debug, Serialize)]
pub struct ContractView {
    #[serde(flatten)]
    pub contract: Contract,
    #[serde(with = "opt_date_str")]
    pub initial_term_end: Option<Date>,
    #[serde(with = "opt_date_str")]
    pub last_day_to_cancel: Option<Date>,
    #[serde(with = "opt_date_str")]
    pub renewal_notice_due: Option<Date>,
    pub renewed: bool,
    pub subscriptions: Vec<SubscriptionRef>,
}

/// A subscription as listed under its contract.
#[derive(Debug, Serialize, FromRow)]
pub struct SubscriptionRef {
    pub id: Uuid,
    pub product: String,
    pub state: String,
}

/// A new contract.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewContract {
    pub customer: Uuid,
    pub billing_account: Uuid,
    #[serde(with = "date_str")]
    pub start: Date,
    pub initial_months: u16,
    pub notice_months: u16,
    pub renews: bool,
    pub summary_before_conclusion: bool,
    pub bundle_code: Option<String>,
}

pub async fn create_contract(
    pool: &PgPool,
    today: Date,
    n: NewContract,
) -> Result<Contract, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let out = create_contract_in(&mut tx, today, "api", n).await?;
    tx.commit().await?;
    Ok(out)
}

/// [`create_contract`] inside the caller's transaction.
pub async fn create_contract_in(
    tx: &mut PgConnection,
    today: Date,
    actor: &'static str,
    n: NewContract,
) -> Result<Contract, Problem> {
    let consumer = customer_exists(&mut *tx, n.customer).await?;
    let owner: Option<Uuid> =
        sqlx::query_scalar("SELECT customer_id FROM billing_accounts WHERE id = $1")
            .bind(n.billing_account)
            .fetch_optional(&mut *tx)
            .await?;
    if owner != Some(n.customer) {
        return Err(Problem::invalid(
            "account.customer-mismatch",
            "the billing account must exist and belong to the customer",
        ));
    }
    let terms = Terms {
        consumer,
        start: n.start,
        initial_months: n.initial_months,
        notice_months: n.notice_months,
        renews: n.renews,
    };
    contract::validate(&terms)?;
    let state = if n.summary_before_conclusion {
        "effective"
    } else {
        "awaiting_approval"
    };
    let c: Contract = sqlx::query_as(
        "INSERT INTO contracts (id, customer_id, billing_account_id, consumer, start_on, initial_months,
             notice_months, renews, bundle_code, summary_before_conclusion, state, created_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING *",
    )
    .bind(Uuid::now_v7())
    .bind(n.customer)
    .bind(n.billing_account)
    .bind(consumer)
    .bind(n.start)
    .bind(i32::from(n.initial_months))
    .bind(i32::from(n.notice_months))
    .bind(n.renews)
    .bind(&n.bundle_code)
    .bind(n.summary_before_conclusion)
    .bind(state)
    .bind(today)
    .fetch_one(&mut *tx)
    .await?;
    record(
        &mut *tx,
        change(
            actor,
            format!("contract/{}", c.id),
            "contract-created",
            today,
            Payload::of(&event_contract::Created {
                id: c.id,
                state: c.state.clone(),
            }),
        ),
    )
    .await?;
    lifecycle::product(
        &mut *tx,
        today,
        c.id,
        lifecycle::Product::Created,
        today,
        None,
    )
    .await?;
    if c.state == "effective" {
        lifecycle::product(
            &mut *tx,
            today,
            c.id,
            lifecycle::Product::Active,
            c.start_on,
            None,
        )
        .await?;
    }
    Ok(c)
}

async fn contract_row(conn: &mut PgConnection, id: Uuid, lock: bool) -> Result<Contract, Problem> {
    let q = if lock {
        "SELECT * FROM contracts WHERE id = $1 FOR UPDATE"
    } else {
        "SELECT * FROM contracts WHERE id = $1"
    };
    sqlx::query_as(q)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| Problem::not_found("contract"))
}

pub async fn contract_view(
    pool: &PgPool,
    id: Uuid,
    lead_days: u16,
    today: Date,
) -> Result<ContractView, Problem> {
    let mut conn = pool.acquire().await?;
    let c = contract_row(&mut conn, id, false).await?;
    let subscriptions = sqlx::query_as(
        "SELECT id, product, state FROM subscriptions WHERE contract_id = $1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let t = c.terms();
    Ok(ContractView {
        initial_term_end: contract::initial_term_end(&t),
        last_day_to_cancel: contract::last_day_to_cancel(&t),
        renewal_notice_due: contract::renewal_notice_due(&t, lead_days),
        renewed: contract::is_renewed(&t, today),
        contract: c,
        subscriptions,
    })
}

/// The approval in text form (§ 54 Abs. 3 TKG).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    #[serde(with = "date_str")]
    pub approved_on: Date,
}

pub async fn approve(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    a: Approval,
) -> Result<Contract, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let out = approve_in(&mut tx, today, "api", id, a).await?;
    tx.commit().await?;
    Ok(out)
}

/// [`approve`] inside the caller's transaction.
pub async fn approve_in(
    tx: &mut PgConnection,
    today: Date,
    actor: &'static str,
    id: Uuid,
    a: Approval,
) -> Result<Contract, Problem> {
    let c = contract_row(&mut *tx, id, true).await?;
    if c.state != "awaiting_approval" {
        return Err(Problem::conflict(
            "contract.state",
            format!("a contract in state {} needs no approval", c.state),
        ));
    }
    let c: Contract = sqlx::query_as(
        "UPDATE contracts SET state = 'effective', approved_on = $2 WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(a.approved_on)
    .fetch_one(&mut *tx)
    .await?;
    let mut change = change(
        actor,
        format!("contract/{id}"),
        "contract-approved",
        today,
        Payload::of(&event_contract::Approved {
            id,
            state: "effective".into(),
        }),
    );
    change.effective_on = Some(a.approved_on);
    record(&mut *tx, change).await?;
    let from = c.start_on.max(a.approved_on);
    lifecycle::product(&mut *tx, today, id, lifecycle::Product::Active, from, None).await?;
    lifecycle::order(&mut *tx, today, id).await?;
    Ok(c)
}

pub async fn void(pool: &PgPool, today: Date, id: Uuid) -> Result<Contract, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let c = contract_row(&mut tx, id, true).await?;
    if c.state != "awaiting_approval" {
        return Err(Problem::conflict(
            "contract.state",
            "only a contract awaiting approval can be voided",
        )
        .fix("terminate an effective contract instead"));
    }
    let c: Contract =
        sqlx::query_as("UPDATE contracts SET state = 'voided' WHERE id = $1 RETURNING *")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let voided: Vec<Uuid> = sqlx::query_scalar("UPDATE subscriptions SET state = 'voided' WHERE contract_id = $1 AND state = 'ordered' RETURNING id")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    record(
        &mut tx,
        api_change(
            format!("contract/{id}"),
            "contract-voided",
            today,
            Payload::of(&event_contract::Voided {
                id,
                state: "voided".into(),
            }),
        ),
    )
    .await?;
    for s in voided {
        record(
            &mut tx,
            api_change(
                format!("subscription/{s}"),
                "subscription-voided",
                today,
                Payload::of(&subscription::Voided {
                    id: s,
                    state: "voided".into(),
                }),
            ),
        )
        .await?;
    }
    let rule = Some(rules::TKG_54_3_APPROVAL.id);
    lifecycle::product(
        &mut tx,
        today,
        id,
        lifecycle::Product::Cancelled,
        today,
        rule,
    )
    .await?;
    lifecycle::order(&mut tx, today, id).await?;
    // An erasure another role asked for while the contract awaited approval completes now.
    crate::erasure::complete_pending(&mut tx, today, c.customer_id).await?;
    tx.commit().await?;
    Ok(c)
}

/// A termination as received.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTermination {
    #[serde(with = "date_str")]
    pub received_on: Date,
    #[serde(default, with = "opt_date_str")]
    pub requested_on: Option<Date>,
}

pub async fn preview_termination(
    pool: &PgPool,
    id: Uuid,
    n: &NewTermination,
) -> Result<contract::Termination, Problem> {
    let mut conn = pool.acquire().await?;
    let c = contract_row(&mut conn, id, false).await?;
    Ok(contract::termination(
        &c.terms(),
        n.received_on,
        n.requested_on,
    ))
}

pub async fn terminate(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    n: NewTermination,
) -> Result<contract::Termination, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let termination = terminate_in(&mut tx, today, id, n, None).await?;
    tx.commit().await?;
    Ok(termination)
}

/// Apply a termination and its lifecycle events inside the declaration review transaction.
pub(crate) async fn terminate_in(
    conn: &mut PgConnection,
    today: Date,
    id: Uuid,
    n: NewTermination,
    extraordinary: Option<Date>,
) -> Result<contract::Termination, Problem> {
    let c = contract_row(conn, id, true).await?;
    if c.termination_received_on.is_some() {
        return Err(Problem::conflict(
            "contract.already-terminated",
            "a termination is already recorded for this contract",
        ));
    }
    if c.state != "effective" {
        return Err(Problem::conflict(
            "contract.not-effective",
            format!("a contract in state {} cannot be terminated", c.state),
        ));
    }
    let t = extraordinary.map_or_else(
        || contract::termination(&c.terms(), n.received_on, n.requested_on),
        |effective| contract::Termination {
            effective,
            basis: contract::Basis::ExtraordinaryReviewed,
            rule: None,
            requested_later: false,
        },
    );
    let basis = serde_json::to_value(t.basis).unwrap_or(Value::Null);
    sqlx::query(
        "UPDATE contracts SET termination_received_on = $2, termination_effective_on = $3, termination_basis = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(n.received_on)
    .bind(t.effective)
    .bind(basis.as_str().unwrap_or_default())
    .execute(&mut *conn)
    .await?;
    let terminating: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE subscriptions SET state = 'terminating', ends_on = $2
         WHERE contract_id = $1 AND state IN ('active', 'restricted') RETURNING id",
    )
    .bind(id)
    .bind(t.effective)
    .fetch_all(&mut *conn)
    .await?;
    let voided: Vec<Uuid> = sqlx::query_scalar("UPDATE subscriptions SET state = 'voided' WHERE contract_id = $1 AND state = 'ordered' RETURNING id")
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
    let mut change = api_change(
        format!("contract/{id}"),
        "termination-received",
        today,
        Payload::of(&event_contract::TerminationReceived {
            id,
            effective_on: t.effective,
            basis: basis.as_str().unwrap_or_default().to_owned(),
            rule: t.rule.map(str::to_owned),
        }),
    );
    change.effective_on = Some(t.effective);
    record(&mut *conn, change).await?;
    for s in terminating {
        let mut ch = api_change(
            format!("subscription/{s}"),
            "subscription-terminating",
            today,
            Payload::of(&subscription::TerminationScheduled {
                id: s,
                state: "terminating".into(),
            }),
        );
        ch.effective_on = Some(t.effective);
        record(&mut *conn, ch).await?;
    }
    for s in voided {
        record(
            &mut *conn,
            api_change(
                format!("subscription/{s}"),
                "subscription-voided",
                today,
                Payload::of(&subscription::Voided {
                    id: s,
                    state: "voided".into(),
                }),
            ),
        )
        .await?;
    }
    let state = lifecycle::Product::PendingTerminate;
    lifecycle::product(&mut *conn, today, id, state, t.effective, t.rule).await?;
    lifecycle::order(&mut *conn, today, id).await?;
    Ok(t)
}

pub async fn transparency(
    pool: &PgPool,
    id: Uuid,
    on: Date,
) -> Result<contract::TransparencyBlock, Problem> {
    let mut conn = pool.acquire().await?;
    let c = contract_row(&mut conn, id, false).await?;
    if !c.consumer {
        return Err(Problem::new(
            axum::http::StatusCode::NOT_FOUND,
            "contract.no-transparency-block",
            "TK-TransparenzV § 4 requires the contract block on consumer bills only",
        )
        .rule(Some(rules::TKTV_4_BLOCK.id)));
    }
    let salutation: String = sqlx::query_scalar("SELECT salutation FROM customers WHERE id = $1")
        .bind(c.customer_id)
        .fetch_one(&mut *conn)
        .await?;
    let you = contract::Salutation::parse(&salutation).unwrap_or_default();
    contract::transparency(&c.terms(), on, you).ok_or_else(|| {
        Problem::new(
            axum::http::StatusCode::NOT_FOUND,
            "contract.no-transparency-block",
            "contracts of one month or less carry no contract block",
        )
        .rule(Some(rules::TKTV_4_BLOCK.id))
    })
}

// ---------------------------------------------------------------- subscriptions

/// A subscription row.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Subscription {
    pub id: Uuid,
    pub contract_id: Uuid,
    pub product: String,
    pub state: String,
    #[serde(with = "opt_date_str")]
    pub active_from: Option<Date>,
    #[serde(with = "opt_date_str")]
    pub ends_on: Option<Date>,
    pub term_months: Option<i32>,
    #[serde(with = "date_str")]
    pub created_on: Date,
}

/// A plan assignment `[from, to)`.
#[derive(Debug, Serialize, FromRow)]
pub struct PlanSlice {
    pub plan: String,
    pub book_version: String,
    #[serde(with = "date_str")]
    pub from_on: Date,
    #[serde(with = "opt_date_str")]
    pub to_on: Option<Date>,
}

/// An identifier assignment `[from, to)`.
#[derive(Debug, Serialize, FromRow)]
pub struct IdentifierSlice {
    pub kind: String,
    pub value: String,
    #[serde(with = "date_str")]
    pub from_on: Date,
    #[serde(with = "opt_date_str")]
    pub to_on: Option<Date>,
}

/// A subscription with its plans and identifiers.
#[derive(Debug, Serialize)]
pub struct SubscriptionView {
    #[serde(flatten)]
    pub subscription: Subscription,
    pub plans: Vec<PlanSlice>,
    pub identifiers: Vec<IdentifierSlice>,
}

/// A new subscription on a contract.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSubscription {
    pub product: String,
    pub plan: String,
    pub book_version: String,
    pub term_months: Option<u16>,
    #[serde(default)]
    pub term_extension_consent: bool,
}

pub async fn create_subscription(
    pool: &PgPool,
    today: Date,
    contract_id: Uuid,
    n: NewSubscription,
) -> Result<SubscriptionView, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let out = create_subscription_in(&mut tx, today, "api", contract_id, n).await?;
    tx.commit().await?;
    Ok(out)
}

/// [`create_subscription`] inside the caller's transaction.
pub async fn create_subscription_in(
    tx: &mut PgConnection,
    today: Date,
    actor: &'static str,
    contract_id: Uuid,
    n: NewSubscription,
) -> Result<SubscriptionView, Problem> {
    let c = contract_row(&mut *tx, contract_id, true).await?;
    if !matches!(c.state.as_str(), "awaiting_approval" | "effective")
        || c.termination_received_on.is_some()
    {
        return Err(Problem::conflict(
            "contract.state",
            "subscriptions can only be added to a running contract",
        ));
    }
    let start = today.max(c.start_on);
    if let Some(months) = n.term_months
        && let Some(extended) =
            contract::addon_extension(&c.terms(), start, months, n.term_extension_consent)?
    {
        sqlx::query("UPDATE contracts SET initial_months = $2 WHERE id = $1")
            .bind(contract_id)
            .bind(i32::from(extended))
            .execute(&mut *tx)
            .await?;
        record(
            &mut *tx,
            change(
                actor,
                format!("contract/{contract_id}"),
                "term-extended",
                today,
                Payload::of(&event_contract::TermExtended {
                    id: contract_id,
                    initial_months: u32::from(extended),
                    rule: rules::TKG_66_3_ADDON.id.to_owned(),
                }),
            ),
        )
        .await?;
    }
    let s: Subscription = sqlx::query_as(
        "INSERT INTO subscriptions (id, contract_id, product, state, term_months, created_on)
         VALUES ($1, $2, $3, 'ordered', $4, $5) RETURNING *",
    )
    .bind(Uuid::now_v7())
    .bind(contract_id)
    .bind(&n.product)
    .bind(n.term_months.map(i32::from))
    .bind(today)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO plan_assignments (subscription_id, plan, book_version, valid) VALUES ($1, $2, $3, daterange($4, NULL, '[)'))")
        .bind(s.id)
        .bind(&n.plan)
        .bind(&n.book_version)
        .bind(start)
        .execute(&mut *tx)
        .await?;
    record(
        &mut *tx,
        change(
            actor,
            format!("subscription/{}", s.id),
            "subscription-created",
            today,
            Payload::of(&subscription::Created {
                id: s.id,
                contract: contract_id,
                state: "ordered".into(),
            }),
        ),
    )
    .await?;
    let view = subscription_view_in(&mut *tx, s.id).await?;
    Ok(view)
}

async fn subscription_view_in(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<SubscriptionView, Problem> {
    let subscription: Subscription = sqlx::query_as("SELECT * FROM subscriptions WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| Problem::not_found("subscription"))?;
    let plans = sqlx::query_as(
        "SELECT plan, book_version, lower(valid) AS from_on, upper(valid) AS to_on
         FROM plan_assignments WHERE subscription_id = $1 ORDER BY lower(valid)",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let identifiers = sqlx::query_as(
        "SELECT kind, value, lower(valid) AS from_on, upper(valid) AS to_on
         FROM identifiers WHERE subscription_id = $1 ORDER BY kind, lower(valid)",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(SubscriptionView {
        subscription,
        plans,
        identifiers,
    })
}

pub async fn subscription_view(pool: &PgPool, id: Uuid) -> Result<SubscriptionView, Problem> {
    let mut conn = pool.acquire().await?;
    subscription_view_in(&mut conn, id).await
}

/// A dated lifecycle step.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnDate {
    #[serde(with = "date_str")]
    pub on: Date,
}

/// Applies a lifecycle transition through the pure state machine.
pub async fn step(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    event: Transition,
    on: Date,
) -> Result<SubscriptionView, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let view = step_in(&mut tx, today, id, event, on, "api").await?;
    tx.commit().await?;
    Ok(view)
}

pub(crate) async fn step_in(
    conn: &mut PgConnection,
    today: Date,
    id: Uuid,
    event: Transition,
    on: Date,
    actor: &'static str,
) -> Result<SubscriptionView, Problem> {
    let s: Subscription = sqlx::query_as("SELECT * FROM subscriptions WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| Problem::not_found("subscription"))?;
    if event == Transition::Activate {
        let c = contract_row(conn, s.contract_id, true).await?;
        if actor == "api"
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM carrier_orders WHERE subscription = $1)",
            )
            .bind(id)
            .fetch_one(&mut *conn)
            .await?
        {
            return Err(Problem::conflict(
                "carrier.conflict",
                "Dieser Anschluss wartet auf die Erledigungsmeldung des Netzbetreibers.",
            ));
        }
        if actor == "spri" && on < c.start_on {
            return Err(Problem::conflict(
                "carrier.conflict",
                "Das Erledigungsdatum liegt vor Vertragsbeginn.",
            ));
        }
        if c.state == "awaiting_approval" {
            return Err(Problem::conflict(
                "contract.awaiting-approval",
                "the contract summary came after conclusion and the customer has not approved the contract in text form",
            )
            .rule(Some(rules::TKG_54_3_APPROVAL.id))
            .fix("record the approval with POST /contracts/{id}/approval first"));
        }
        if c.state != "effective" {
            return Err(Problem::conflict(
                "contract.not-effective",
                "the contract is not effective",
            ));
        }
    }
    let state = SubscriptionState::parse(&s.state)
        .ok_or_else(|| Problem::conflict("subscription.transition", "unknown state"))?;
    let next = contract::transition(state, event)?;
    let state = next.as_str().to_owned();
    let (kind, ev) = match event {
        Transition::Activate => (
            "subscription-activated",
            Payload::of(&subscription::Activated { id, state }),
        ),
        Transition::Restrict => (
            "subscription-restricted",
            Payload::of(&subscription::Restricted { id, state }),
        ),
        Transition::Lift => (
            "subscription-restriction-lifted",
            Payload::of(&subscription::RestrictionLifted { id, state }),
        ),
        Transition::Void => (
            "subscription-voided",
            Payload::of(&subscription::Voided { id, state }),
        ),
        Transition::Terminate => (
            "subscription-terminating",
            Payload::of(&subscription::TerminationScheduled { id, state }),
        ),
        Transition::End => (
            "subscription-ended",
            Payload::of(&subscription::Ended { id, state }),
        ),
    };
    sqlx::query("UPDATE subscriptions SET state = $2, active_from = CASE WHEN $3 THEN $4 ELSE active_from END WHERE id = $1")
        .bind(id)
        .bind(next.as_str())
        .bind(event == Transition::Activate)
        .bind(on)
        .execute(&mut *conn)
        .await?;
    let mut change = api_change(format!("subscription/{id}"), kind, today, ev);
    change.actor = actor;
    change.effective_on = Some(on);
    record(&mut *conn, change).await?;
    lifecycle::order(&mut *conn, today, s.contract_id).await?;
    subscription_view_in(conn, id).await
}

/// A plan change from a date.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanChange {
    pub plan: String,
    pub book_version: String,
    #[serde(with = "date_str")]
    pub from: Date,
}

pub async fn change_plan(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    p: PlanChange,
) -> Result<SubscriptionView, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let view = change_plan_in(&mut tx, today, id, p).await?;
    tx.commit().await?;
    Ok(view)
}

pub(crate) async fn change_plan_in(
    conn: &mut PgConnection,
    today: Date,
    id: Uuid,
    p: PlanChange,
) -> Result<SubscriptionView, Problem> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM subscriptions WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    match state.as_deref() {
        None => return Err(Problem::not_found("subscription")),
        Some("ordered" | "active" | "restricted") => {}
        Some(s) => {
            return Err(Problem::conflict(
                "subscription.transition",
                format!("a subscription in state {s} cannot change its plan"),
            ));
        }
    }
    let current: Option<(Date, Option<Date>)> = sqlx::query_as(
        "SELECT lower(valid), upper(valid) FROM plan_assignments WHERE subscription_id = $1 AND valid @> $2::date",
    )
    .bind(id)
    .bind(p.from)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((lower, upper)) = current else {
        return Err(Problem::invalid(
            "request.invalid",
            "no plan assignment covers that date; a change must start within the current assignment",
        ));
    };
    if lower == p.from {
        sqlx::query("UPDATE plan_assignments SET plan = $3, book_version = $4 WHERE subscription_id = $1 AND lower(valid) = $2")
            .bind(id)
            .bind(lower)
            .bind(&p.plan)
            .bind(&p.book_version)
            .execute(&mut *conn)
            .await?;
    } else {
        sqlx::query("UPDATE plan_assignments SET valid = daterange(lower(valid), $3, '[)') WHERE subscription_id = $1 AND lower(valid) = $2")
            .bind(id)
            .bind(lower)
            .bind(p.from)
            .execute(&mut *conn)
            .await?;
        sqlx::query("INSERT INTO plan_assignments (subscription_id, plan, book_version, valid) VALUES ($1, $2, $3, daterange($4, $5, '[)'))")
            .bind(id)
            .bind(&p.plan)
            .bind(&p.book_version)
            .bind(p.from)
            .bind(upper)
            .execute(&mut *conn)
            .await?;
    }
    let mut change = api_change(
        format!("subscription/{id}"),
        "plan-changed",
        today,
        Payload::of(&subscription::PlanChanged {
            id,
            plan: p.plan.clone(),
            book_version: p.book_version.clone(),
        }),
    );
    change.effective_on = Some(p.from);
    record(conn, change).await?;
    subscription_view_in(conn, id).await
}

/// An identifier from a date.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewIdentifier {
    pub kind: String,
    pub value: String,
    #[serde(with = "date_str")]
    pub from: Date,
}

pub async fn assign_identifier(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    n: NewIdentifier,
) -> Result<SubscriptionView, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM subscriptions WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(Problem::not_found("subscription"));
    }
    sqlx::query("INSERT INTO identifiers (subscription_id, kind, value, valid) VALUES ($1, $2, $3, daterange($4, NULL, '[)'))")
        .bind(id)
        .bind(&n.kind)
        .bind(&n.value)
        .bind(n.from)
        .execute(&mut *tx)
        .await?;
    // The event names the kind only: identifier values are personal data.
    let mut change = api_change(
        format!("subscription/{id}"),
        "identifier-assigned",
        today,
        Payload::of(&subscription::IdentifierAssigned {
            id,
            kind: n.kind.clone(),
        }),
    );
    change.effective_on = Some(n.from);
    record(&mut tx, change).await?;
    let view = subscription_view_in(&mut tx, id).await?;
    tx.commit().await?;
    Ok(view)
}

// ---------------------------------------------------------------- events

// ---------------------------------------------------------------- changes after signup

/// A future-dated change is not supported: billd's copy and the bills follow a change as
/// soon as it is recorded.
fn not_future(from: Date, today: Date) -> Result<(), Problem> {
    if from > today {
        return Err(Problem::invalid(
            "request.invalid",
            "`from` is in the future: a change takes effect today or earlier",
        )
        .fix("record the change on the day it takes effect"));
    }
    Ok(())
}

fn changed(
    subject: String,
    kind: &'static str,
    today: Date,
    from: Date,
    event: Payload,
) -> Change<'static> {
    Change {
        subject,
        kind,
        event,
        business_date: today,
        effective_on: Some(from),
        actor: "api",
        dedup: None,
    }
}

/// A new address from a date.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAddress {
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub country: Option<String>,
    #[serde(with = "date_str")]
    pub from: Date,
}

/// Records a move (§ 60 TKG is a duty of M7; this is the address). Sealed bills keep the
/// address they were sealed with.
pub async fn move_customer(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    n: NewAddress,
) -> Result<Customer, Problem> {
    not_future(n.from, today)?;
    if [&n.street, &n.postcode, &n.city]
        .iter()
        .any(|s| s.trim().is_empty())
    {
        return Err(Problem::invalid(
            "request.invalid",
            "street, postcode and city are required",
        ));
    }
    if let Some(c) = &n.country
        && !(c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase()))
    {
        return Err(Problem::invalid(
            "request.invalid",
            "country is a two-letter code such as DE",
        ));
    }
    let mut tx = telco_service::provenance::begin(pool).await?;
    let c: Customer = sqlx::query_as(
        "UPDATE customers SET street = $2, postcode = $3, city = $4, country = COALESCE($5, country)
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(n.street.trim())
    .bind(n.postcode.trim())
    .bind(n.city.trim())
    .bind(&n.country)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Problem::not_found("customer"))?;
    record(
        &mut tx,
        changed(
            format!("customer/{id}"),
            "customer-moved",
            today,
            n.from,
            Payload::of(&customer::Moved { id, from: n.from }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(c)
}

/// How an account pays from a date.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaymentChange {
    #[serde(default)]
    pub payment_method: NewPaymentMethod,
    pub mandate_reference: Option<String>,
    #[serde(default, with = "telco_core::period::opt_date_str")]
    pub mandate_signed_on: Option<Date>,
    pub iban: Option<String>,
    #[serde(with = "date_str")]
    pub from: Date,
}

/// Switches an account to transfer or direct debit, validated as at creation.
pub async fn change_payment(
    pool: &PgPool,
    today: Date,
    issuer: &telco_core::document::Issuer,
    id: Uuid,
    c: PaymentChange,
) -> Result<BillingAccount, Problem> {
    not_future(c.from, today)?;
    let check = NewAccount {
        customer: Uuid::nil(),
        payment_terms_days: None,
        vat_id: None,
        buyer_reference: None,
        peppol_id: None,
        parent: None,
        invoice_email: None,
        payment_method: c.payment_method,
        mandate_reference: c.mandate_reference.clone(),
        mandate_signed_on: c.mandate_signed_on,
        iban: c.iban.clone(),
    };
    let iban = check.check_payment(issuer)?;
    let (method, mandate, signed, iban) = match c.payment_method {
        NewPaymentMethod::Transfer => ("transfer", None, None, None),
        NewPaymentMethod::DirectDebit => (
            "direct-debit",
            c.mandate_reference,
            c.mandate_signed_on,
            iban,
        ),
    };
    let mut tx = telco_service::provenance::begin(pool).await?;
    let a: BillingAccount = sqlx::query_as(
        "UPDATE billing_accounts SET payment_method = $2, mandate_reference = $3, mandate_signed_on = $4, iban = $5
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(method)
    .bind(&mandate)
    .bind(signed)
    .bind(&iban)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Problem::not_found("billing account"))?;
    record(
        &mut tx,
        changed(
            format!("billing-account/{id}"),
            "billing-account-changed",
            today,
            c.from,
            Payload::of(&billing_account::Changed {
                id,
                field: "payment_method".into(),
                from: c.from,
            }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(a)
}

/// Where an account's invoices go (`null` removes it).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvoiceEmail {
    pub invoice_email: Option<String>,
}

/// Sets or removes the invoice email: a business bill held for a missing one seals on
/// the next pass.
pub async fn change_invoice_email(
    pool: &PgPool,
    today: Date,
    id: Uuid,
    e: InvoiceEmail,
) -> Result<BillingAccount, Problem> {
    let email = e
        .invoice_email
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(m) = &email
        && (!m.contains('@')
            || m.chars().any(char::is_whitespace)
            || !m.rsplit('@').next().is_some_and(|d| d.contains('.')))
    {
        return Err(Problem::invalid(
            "request.invalid",
            "invoice_email is not an email address",
        ));
    }
    let mut tx = telco_service::provenance::begin(pool).await?;
    let a: BillingAccount =
        sqlx::query_as("UPDATE billing_accounts SET invoice_email = $2 WHERE id = $1 RETURNING *")
            .bind(id)
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| Problem::not_found("billing account"))?;
    record(
        &mut tx,
        changed(
            format!("billing-account/{id}"),
            "billing-account-changed",
            today,
            today,
            Payload::of(&billing_account::Changed {
                id,
                field: "invoice_email".into(),
                from: today,
            }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(a)
}

// ---------------------------------------------------------------- the Desk's reads

/// A customer found by search, with the numbers of its accounts.
#[derive(Debug, Serialize)]
pub struct Found {
    pub id: Uuid,
    pub name: String,
    pub city: String,
    pub consumer: bool,
    pub accounts: Vec<FoundAccount>,
}

/// An account of a found customer.
#[derive(Debug, Serialize)]
pub struct FoundAccount {
    pub id: Uuid,
    pub number: String,
}

#[derive(FromRow)]
struct FoundRow {
    id: Uuid,
    name: Option<String>,
    city: Option<String>,
    consumer: bool,
    accounts: Value,
}

/// Customers whose name contains `q`, or whose account number is `q` (`KD-000001`,
/// `01`): two to 100 characters, up to 20 customers per page.
pub async fn search(
    pool: &PgPool,
    q: &str,
    after: Option<Uuid>,
) -> Result<telco_service::page::Page<Found>, Problem> {
    const LIMIT: u16 = 20;
    let q = q.trim();
    if q.chars().count() < 2 || q.chars().count() > 100 {
        return Err(Problem::invalid(
            "request.invalid",
            "q needs 2 to 100 characters",
        ));
    }
    let number: Option<i64> = q
        .trim_start_matches("KD-")
        .trim_start_matches("kd-")
        .trim_start_matches('0')
        .parse()
        .ok();
    let like = format!(
        "%{}%",
        q.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let rows: Vec<FoundRow> = sqlx::query_as(
        "SELECT c.id, c.name, c.city, c.consumer,
                COALESCE(json_agg(json_build_object('id', a.id, 'number', a.number) ORDER BY a.number)
                         FILTER (WHERE a.id IS NOT NULL), '[]') AS accounts
         FROM (SELECT c.* FROM customers c
         WHERE (c.name ILIKE $1
            OR c.id = (SELECT customer_id FROM billing_accounts WHERE number = $2))
           AND ($3::uuid IS NULL OR (c.name, c.id) > (SELECT name, id FROM customers WHERE id = $3))
         ORDER BY c.name, c.id LIMIT $4) c
         LEFT JOIN billing_accounts a ON a.customer_id = c.id
         GROUP BY c.id, c.name, c.city, c.consumer ORDER BY c.name, c.id",
    )
    .bind(&like)
    .bind(number)
    .bind(after)
    .bind(i64::from(LIMIT) + 1)
    .fetch_all(pool)
    .await?;
    let items = rows
        .into_iter()
        .map(|r| Found {
            id: r.id,
            name: r.name.unwrap_or_default(),
            city: r.city.unwrap_or_default(),
            consumer: r.consumer,
            accounts: r
                .accounts
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    Some(FoundAccount {
                        id: a["id"].as_str()?.parse().ok()?,
                        number: customer_number_of(a["number"].as_i64()?),
                    })
                })
                .collect(),
        })
        .collect();
    Ok(telco_service::page::Page::from_rows(
        items,
        usize::from(LIMIT),
        |c| c.id.to_string(),
    ))
}

/// The contracts an account pays, with their law-derived dates.
pub async fn account_contracts(
    pool: &PgPool,
    account: Uuid,
    lead_days: u16,
    today: Date,
) -> Result<Vec<ContractView>, Problem> {
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing_accounts WHERE id = $1")
        .bind(account)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        return Err(Problem::not_found("billing account"));
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contracts WHERE billing_account_id = $1 ORDER BY start_on, id",
    )
    .bind(account)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(contract_view(pool, id, lead_days, today).await?);
    }
    Ok(out)
}
