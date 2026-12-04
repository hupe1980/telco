//! Letters contractd writes: the renewal notice (§ 56 Abs. 3 TKG). It needs only the
//! contract, the customer and the operator file, so it stays with the contract.

use sqlx::PgPool;
use telco_core::contract::Salutation;
use telco_core::document::{Address, Issuer, Letter, Recipient};
use telco_service::problem::Problem;
use time::Date;
use uuid::Uuid;

use crate::store::{BillingAccount, Contract, Customer, customer_number_of};

/// The recipient as a document prints them.
pub fn recipient(c: &Customer, a: &BillingAccount) -> Recipient {
    Recipient {
        // An erased customer is named by nothing but the customer number.
        name: c.name.clone().unwrap_or_default(),
        address: Address {
            street: c.street.clone().unwrap_or_default(),
            postcode: c.postcode.clone().unwrap_or_default(),
            city: c.city.clone().unwrap_or_default(),
            country: c.country.clone(),
        },
        consumer: c.consumer,
        salutation: Salutation::parse(&c.salutation).unwrap_or_default(),
        customer_number: customer_number_of(a.number),
        vat_id: a.vat_id.clone(),
        buyer_reference: a.buyer_reference.clone(),
        email: a.invoice_email.clone(),
    }
}

/// The renewal notice of a contract as of `today`.
pub async fn renewal_notice(
    pool: &PgPool,
    issuer: &Issuer,
    contract: Uuid,
    today: Date,
) -> Result<Letter, Problem> {
    let mut conn = pool.acquire().await?;
    let c: Contract = sqlx::query_as("SELECT * FROM contracts WHERE id = $1")
        .bind(contract)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| Problem::not_found("contract"))?;
    let a: BillingAccount = sqlx::query_as("SELECT * FROM billing_accounts WHERE id = $1")
        .bind(c.billing_account_id)
        .fetch_one(&mut *conn)
        .await?;
    let customer: Customer = sqlx::query_as("SELECT * FROM customers WHERE id = $1")
        .bind(a.customer_id)
        .fetch_one(&mut *conn)
        .await?;
    let terminated = c.termination_received_on.is_some() || c.state != "effective";
    Ok(telco_core::document::renewal_notice(
        issuer,
        &recipient(&customer, &a),
        &c.terms(),
        terminated,
        today,
    )?)
}

/// A letter as PDF/UA-1 and PDF/A-3b, typeset within the shared bounds.
pub async fn pdf(letter: Letter) -> Result<Vec<u8>, Problem> {
    telco_service::slots::bounded(move || telco_render::pdf::letter(&letter)).await
}
