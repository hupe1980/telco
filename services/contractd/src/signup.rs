//! `POST /signups`: a sold contract in one call — customer, billing account, contract and
//! its subscriptions, in one transaction, idempotent on the seller's order reference.
//!
//! The shape follows a sales system's hand-over: the seller's `order_reference`, the
//! day it `concluded_on`, the `withdrawal_deadline` and `evidence_digest` it carries;
//! `probe: true` answers in full and starts nothing anyone hears of (the transaction is
//! rolled back); a refusal names the field by its JSON `pointer`. Every event of the
//! contract carries the order reference as the `CloudEvents` extension `orderref`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use telco_core::period::{date_str, opt_date_str};
use telco_core::quote::PlanRef;
use time::Date;

use crate::problem::Problem;
use crate::store::{self, NewAccount, NewContract, NewCustomer, NewPaymentMethod, NewSubscription};

/// The customer, as on `POST /customers`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomerPart {
    pub name: String,
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub country: Option<String>,
    pub consumer: bool,
    pub salutation: String,
}

/// How the customer pays, as on `POST /billing-accounts` (without the customer).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPart {
    pub payment_terms_days: Option<i32>,
    pub vat_id: Option<String>,
    pub buyer_reference: Option<String>,
    pub peppol_id: Option<String>,
    pub invoice_email: Option<String>,
    #[serde(default)]
    pub payment_method: Payment,
    pub mandate_reference: Option<String>,
    #[serde(default, with = "opt_date_str")]
    pub mandate_signed_on: Option<Date>,
    pub iban: Option<String>,
}

/// `transfer` or `direct-debit`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Payment {
    #[default]
    Transfer,
    DirectDebit,
}

/// The contract's terms; `approved_on` when the § 54 Abs. 3 approval was already given.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractPart {
    #[serde(with = "date_str")]
    pub start: Date,
    pub initial_months: u16,
    pub notice_months: u16,
    pub renews: bool,
    pub summary_before_conclusion: bool,
    pub bundle_code: Option<String>,
    #[serde(default, with = "opt_date_str")]
    pub approved_on: Option<Date>,
}

/// One line sold: a product on a plan, named `book@version/plan`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionPart {
    pub product: String,
    pub plan: String,
    pub term_months: Option<u16>,
}

/// A sold contract.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signup {
    /// The seller's reference; the call is idempotent on it.
    pub order_reference: String,
    /// Answer in full, start nothing.
    #[serde(default)]
    pub probe: bool,
    /// The day the contract was concluded.
    #[serde(with = "date_str")]
    pub concluded_on: Date,
    /// The last day a withdrawal is in time, as the seller computed it.
    #[serde(default, with = "opt_date_str")]
    pub withdrawal_deadline: Option<Date>,
    /// The head of the seller's evidence chain.
    pub evidence_digest: Option<String>,
    pub customer: CustomerPart,
    #[serde(default)]
    pub account: AccountPart,
    pub contract: ContractPart,
    pub subscriptions: Vec<SubscriptionPart>,
}

impl CustomerPart {
    fn input(&self) -> NewCustomer {
        NewCustomer {
            name: self.name.clone(),
            street: self.street.clone(),
            postcode: self.postcode.clone(),
            city: self.city.clone(),
            country: self.country.clone(),
            consumer: self.consumer,
            salutation: self.salutation.clone(),
        }
    }
}

impl AccountPart {
    fn input(&self, customer: uuid::Uuid) -> NewAccount {
        NewAccount {
            customer,
            payment_terms_days: self.payment_terms_days,
            vat_id: self.vat_id.clone(),
            buyer_reference: self.buyer_reference.clone(),
            peppol_id: self.peppol_id.clone(),
            parent: None,
            invoice_email: self.invoice_email.clone(),
            payment_method: match self.payment_method {
                Payment::Transfer => NewPaymentMethod::Transfer,
                Payment::DirectDebit => NewPaymentMethod::DirectDebit,
            },
            mandate_reference: self.mandate_reference.clone(),
            mandate_signed_on: self.mandate_signed_on,
            iban: self.iban.clone(),
        }
    }
}

impl ContractPart {
    fn input(&self, customer: uuid::Uuid, billing_account: uuid::Uuid) -> NewContract {
        NewContract {
            customer,
            billing_account,
            start: self.start,
            initial_months: self.initial_months,
            notice_months: self.notice_months,
            renews: self.renews,
            summary_before_conclusion: self.summary_before_conclusion,
            bundle_code: self.bundle_code.clone(),
        }
    }
}

/// What the call answers: the ids made, and what was taken.
#[derive(Debug, Serialize)]
pub struct Answer {
    pub order_reference: String,
    pub probe: bool,
    pub customer: Value,
    pub billing_account: Value,
    pub contract: Value,
    pub subscriptions: Vec<Value>,
    /// SHA-256 over the request as taken: equal on a replay, different for another order.
    pub request_digest: String,
}

/// The answer, and whether it is a replay of an earlier one.
pub struct Outcome {
    pub answer: Value,
    pub replayed: bool,
}

fn valid_reference(r: &str) -> bool {
    (1..=64).contains(&r.len())
        && r.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
}

fn digest(s: &Signup) -> String {
    let canonical = serde_json::to_vec(s).unwrap_or_default();
    let hex = Sha256::digest(&canonical)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            use std::fmt::Write as _;
            let _ = write!(out, "{b:02x}");
            out
        });
    format!("sha256:{hex}")
}

/// Takes a sold contract, or answers the earlier answer for the same order.
///
/// # Errors
/// A [`Problem`] with a `pointer` to the part that was refused; `409 signup.conflict`
/// when the order reference was already used for another request.
/// Takes a sold contract from `sender`, the key that hands it over: only that sender
/// may later ask by `erasure@1` to erase the customer.
pub async fn signup(
    pool: &PgPool,
    today: Date,
    issuer: &telco_core::document::Issuer,
    sender: &str,
    s: Signup,
) -> Result<Outcome, Problem> {
    if !valid_reference(&s.order_reference) {
        return Err(Problem::invalid(
            "request.invalid",
            "Die Bestellreferenz muss 1 bis 64 Zeichen aus A–Z, a–z, 0–9 und . _ : / - enthalten.",
        )
        .pointer("/order_reference"));
    }
    if s.subscriptions.is_empty() || s.subscriptions.len() > 20 {
        return Err(Problem::invalid(
            "request.invalid",
            "Ein Auftrag muss 1 bis 20 Anschlüsse enthalten.",
        )
        .pointer("/subscriptions"));
    }
    if s.evidence_digest.as_ref().is_some_and(|d| d.len() > 200) {
        return Err(Problem::invalid(
            "request.invalid",
            "Der Nachweis darf höchstens 200 Byte lang sein.",
        )
        .pointer("/evidence_digest"));
    }
    let plans = s
        .subscriptions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            p.plan
                .parse::<PlanRef>()
                .map_err(|r| Problem::from(r).pointer(&format!("/subscriptions/{i}/plan")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let request_digest = digest(&s);

    let mut tx = telco_service::provenance::begin(pool).await?;
    // One signup per order at a time; a concurrent duplicate waits, then replays.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 7401))")
        .bind(&s.order_reference)
        .execute(&mut *tx)
        .await?;
    let earlier: Option<(Option<Vec<u8>>, Value)> =
        sqlx::query_as("SELECT request, answer FROM signups WHERE order_reference = $1")
            .bind(&s.order_reference)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((request, answer)) = earlier {
        // An erased customer's hand-over keeps no digest: a replay is a conflict.
        return if request.as_deref() == Some(request_digest.as_bytes()) {
            Ok(Outcome {
                answer,
                replayed: true,
            })
        } else {
            Err(Problem::conflict(
                "signup.conflict",
                "Diese Bestellreferenz wurde bereits mit anderen Angaben verwendet.",
            )
            .fix("Für eine Wiederholung dieselben Angaben senden. Für einen neuen Auftrag eine neue Bestellreferenz verwenden.")
            .pointer("/order_reference"))
        };
    }
    // Every event this transaction writes names the order.
    sqlx::query("SELECT set_config('telco.orderref', $1, true)")
        .bind(&s.order_reference)
        .execute(&mut *tx)
        .await?;
    let answer = take(&mut tx, today, issuer, &s, &plans, &request_digest).await?;
    let answer = serde_json::to_value(&answer).unwrap_or_default();
    if s.probe {
        tx.rollback().await?;
    } else {
        sqlx::query("INSERT INTO signups (order_reference, sender, request, answer, created_on) VALUES ($1, $2, $3, $4, $5)")
            .bind(&s.order_reference)
            .bind(sender)
            .bind(request_digest.as_bytes())
            .bind(&answer)
            .bind(today)
            .execute(&mut *tx)
            .await?;
        if let Some(contract) = answer["contract"]["id"]
            .as_str()
            .and_then(|c| c.parse().ok())
        {
            crate::lifecycle::order(&mut tx, today, contract).await?;
        }
        tx.commit().await?;
        tracing::info!(order = %s.order_reference, "signup taken");
    }
    Ok(Outcome {
        answer,
        replayed: false,
    })
}

async fn take(
    tx: &mut PgConnection,
    today: Date,
    issuer: &telco_core::document::Issuer,
    sale: &Signup,
    plans: &[PlanRef],
    request_digest: &str,
) -> Result<Answer, Problem> {
    let customer = store::create_customer_in(tx, today, "api", sale.customer.input())
        .await
        .map_err(|p| p.pointer("/customer"))?;
    let account =
        store::create_account_in(tx, today, "api", issuer, sale.account.input(customer.id))
            .await
            .map_err(|p| p.pointer("/account"))?;
    let mut contract = store::create_contract_in(
        tx,
        today,
        "api",
        sale.contract.input(customer.id, account.id),
    )
    .await
    .map_err(|p| p.pointer("/contract"))?;
    contract = sqlx::query_as(
        "UPDATE contracts SET order_reference = $2, concluded_on = $3, withdrawal_deadline = $4,
             evidence_digest = $5 WHERE id = $1 RETURNING *",
    )
    .bind(contract.id)
    .bind(&sale.order_reference)
    .bind(sale.concluded_on)
    .bind(sale.withdrawal_deadline)
    .bind(&sale.evidence_digest)
    .fetch_one(&mut *tx)
    .await?;
    if let (Some(on), "awaiting_approval") = (sale.contract.approved_on, contract.state.as_str()) {
        contract = store::approve_in(
            tx,
            today,
            "api",
            contract.id,
            store::Approval { approved_on: on },
        )
        .await
        .map_err(|p| p.pointer("/contract/approved_on"))?;
    }
    let mut subscriptions = Vec::new();
    for (i, (p, r)) in sale.subscriptions.iter().zip(plans).enumerate() {
        let v = store::create_subscription_in(
            tx,
            today,
            "api",
            contract.id,
            NewSubscription {
                product: p.product.clone(),
                plan: r.plan.clone(),
                book_version: r.book_reference(),
                term_months: p.term_months,
                term_extension_consent: false,
            },
        )
        .await
        .map_err(|e| e.pointer(&format!("/subscriptions/{i}")))?;
        subscriptions.push(json!({ "id": v.subscription.id, "plan": r.to_string(), "state": v.subscription.state }));
    }
    let terms = contract.terms();
    Ok(Answer {
        order_reference: sale.order_reference.clone(),
        probe: sale.probe,
        customer: json!({ "id": customer.id }),
        billing_account: json!({ "id": account.id, "number": store::customer_number_of(account.number) }),
        contract: json!({
            "id": contract.id,
            "state": contract.state,
            "start": telco_core::period::iso(contract.start_on),
            "initial_term_end": telco_core::contract::initial_term_end(&terms).map(telco_core::period::iso),
            "last_day_to_cancel": telco_core::contract::last_day_to_cancel(&terms).map(telco_core::period::iso),
            "withdrawal_deadline": contract.withdrawal_deadline.map(telco_core::period::iso),
        }),
        subscriptions,
        request_digest: request_digest.to_owned(),
    })
}
