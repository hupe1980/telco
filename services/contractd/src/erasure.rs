//! Erasure (Art. 17 GDPR): a customer's name, address and contact leave contractd in one
//! transaction, and one `erasure@1` tells every consumer to erase its copies (Art. 19).
//!
//! What stays: the customer's id and the ids, dates and terms of its accounts and
//! contracts; what the bills and the ledger must keep is billd's and accountingd's, and
//! the event says until when (Art. 17(3)(b) GDPR with § 147 AO, § 257 HGB, § 14b UStG).
//! A customer with a running contract is not erased: the operator is refused; another
//! role's request (the inbox) is answered `pending` and completed when the contract ends.

use crate::roles::{self, RoleEvent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use telco_core::period::{date_str, iso};
use time::{Date, Month};
use uuid::Uuid;

use crate::problem::Problem;
use crate::store::Contract;

/// Why a customer is erased: the profile's `basis`.
pub const BASES: [&str; 6] = [
    "request",
    "retention-ended",
    "consent-withdrawn",
    "objection",
    "order",
    "other",
];

/// What an operator sends: the request's reference and the basis.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// The data subject's request, as the operator files it: 1 to 128 printable ASCII
    /// characters (the stack's client reference).
    pub reference: String,
    /// One of [`BASES`].
    pub basis: String,
}

impl Command {
    /// Refuses a reference or basis the event could not carry.
    pub fn check(&self) -> Result<(), Problem> {
        if !is_reference(&self.reference) {
            return Err(Problem::invalid(
                "request.invalid",
                "Die Referenz der Löschanfrage muss 1 bis 128 druckbare ASCII-Zeichen ohne Leerzeichen am Anfang oder Ende enthalten.",
            )
            .pointer("/reference"));
        }
        if !BASES.contains(&self.basis.as_str()) {
            return Err(Problem::invalid(
                "request.invalid",
                "Grundlage: request, retention-ended, consent-withdrawn, objection, order oder other.",
            )
            .pointer("/basis"));
        }
        Ok(())
    }
}

/// A client reference of the stack: 1 to 128 printable ASCII characters, no space at
/// either end.
pub fn is_reference(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes().all(|b| (b' '..=b'~').contains(&b))
        && !s.starts_with(' ')
        && !s.ends_with(' ')
}

/// One erasure, as recorded (never changed).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Erasure {
    pub id: Uuid,
    pub customer: Uuid,
    pub reference: String,
    pub basis: String,
    /// Who erased: the operator's key, or `inbox:<sender>`.
    pub actor: String,
    #[serde(with = "date_str")]
    pub erased_on: Date,
    /// RFC 3339, UTC.
    pub erased_at: String,
    /// The references the event named (`also_known_as`).
    pub names: Value,
    /// What stays, why and until when.
    pub retained: Value,
    /// The `erasure@1` event's id.
    pub event: Uuid,
}

const ERASURE_ROW: &str = "SELECT id, customer, reference, basis, actor, erased_on,
    to_char(erased_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS erased_at,
    names, retained, event FROM erasures WHERE customer = $1";

/// What [`erase_in`] did.
#[derive(Debug)]
pub enum Outcome {
    /// Erased now (`new`) or before.
    Erased { erasure: Box<Erasure>, new: bool },
    /// A contract still runs; it ends at the latest by the day before `expected_by`.
    Running { expected_by: Date },
}

/// The customer's erasure, if it was erased.
pub async fn find(conn: &mut PgConnection, customer: Uuid) -> Result<Option<Erasure>, Problem> {
    Ok(sqlx::query_as(ERASURE_ROW)
        .bind(customer)
        .fetch_optional(conn)
        .await?)
}

/// The day after the last running contract of `customer` ends (when the endings pass
/// ends it), or `None` when none runs. A contract nobody terminated ends, at the
/// earliest, as if terminated today.
pub async fn running(
    conn: &mut PgConnection,
    today: Date,
    customer: Uuid,
) -> Result<Option<Date>, Problem> {
    let contracts: Vec<Contract> = sqlx::query_as(
        "SELECT * FROM contracts WHERE customer_id = $1 AND state IN ('awaiting_approval', 'effective')",
    )
    .bind(customer)
    .fetch_all(conn)
    .await?;
    Ok(contracts
        .iter()
        .map(|c| {
            let end = c.termination_effective_on.unwrap_or_else(|| {
                telco_core::contract::termination(&c.terms(), today, None).effective
            });
            end.next_day().unwrap_or(end)
        })
        .max())
}

/// Erases `customer` in the caller's transaction, or says why not yet. A second erasure
/// returns the first and emits nothing.
pub async fn erase_in(
    tx: &mut PgConnection,
    today: Date,
    customer: Uuid,
    reference: &str,
    client_reference: Option<&str>,
    basis: &str,
    actor: &str,
) -> Result<Outcome, Problem> {
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM customers WHERE id = $1 FOR UPDATE")
            .bind(customer)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(Problem::not_found("customer"));
    }
    if let Some(erasure) = find(tx, customer).await? {
        return Ok(Outcome::Erased {
            erasure: Box::new(erasure),
            new: false,
        });
    }
    if let Some(expected_by) = running(tx, today, customer).await? {
        return Ok(Outcome::Running { expected_by });
    }
    let names = references(tx, customer).await?;
    let billed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM contracts WHERE customer_id = $1 AND state = 'ended')",
    )
    .bind(customer)
    .fetch_one(&mut *tx)
    .await?;
    let retained = if billed { retained(today) } else { json!([]) };
    clear(tx, today, customer).await?;
    let erased_at: String = sqlx::query_scalar(
        "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(&mut *tx)
    .await?;
    let mut data = json!({
        "profile": "erasure@1",
        "subject": { "kind": "party", "id": customer.to_string(), "scheme": "telco" },
        "basis": basis,
        "erased_at": erased_at,
    });
    if let Some(r) = client_reference.filter(|r| is_reference(r)) {
        data["client_reference"] = json!(r);
    }
    if names.as_array().is_some_and(|n| !n.is_empty()) {
        data["also_known_as"] = names.clone();
    }
    if retained.as_array().is_some_and(|r| !r.is_empty()) {
        data["retained"] = retained.clone();
    }
    // The stack's envelope: the request's reference when there is one, never the
    // person; no partition key.
    let subject = data["client_reference"].as_str().map(str::to_owned);
    let event = roles::emit(
        &mut *tx,
        RoleEvent {
            role: roles::ERASED,
            subject,
            partitionkey: None,
            data,
            business_date: today,
        },
    )
    .await?;
    sqlx::query(
        "INSERT INTO erasures (id, customer, reference, basis, actor, erased_on, erased_at, names, retained, event)
         VALUES ($1, $2, $3, $4, $5, $6, $7::timestamptz, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(customer)
    .bind(reference)
    .bind(basis)
    .bind(actor)
    .bind(today)
    .bind(&erased_at)
    .bind(&names)
    .bind(&retained)
    .bind(event)
    .execute(&mut *tx)
    .await?;
    let erasure = find(tx, customer)
        .await?
        .ok_or_else(|| Problem::not_found("erasure"))?;
    tracing::info!(%customer, actor, "customer erased");
    Ok(Outcome::Erased {
        erasure: Box::new(erasure),
        new: true,
    })
}

/// The references consumers know the customer by: its accounts and contracts, and each
/// hand-over's order reference under the scheme of the sender that made it.
async fn references(conn: &mut PgConnection, customer: Uuid) -> Result<Value, Problem> {
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM billing_accounts WHERE customer_id = $1 ORDER BY number",
    )
    .bind(customer)
    .fetch_all(&mut *conn)
    .await?;
    let contracts: Vec<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT c.id, c.order_reference, s.sender FROM contracts c
         LEFT JOIN signups s ON s.order_reference = c.order_reference
         WHERE c.customer_id = $1 ORDER BY c.created_on, c.id",
    )
    .bind(customer)
    .fetch_all(&mut *conn)
    .await?;
    let mut names: Vec<Value> = accounts
        .iter()
        .map(|a| json!({ "kind": "account", "id": a.to_string(), "scheme": "telco" }))
        .collect();
    names.extend(
        contracts
            .iter()
            .map(|(c, _, _)| json!({ "kind": "contract", "id": c.to_string(), "scheme": "telco" })),
    );
    for (_, order, sender) in &contracts {
        let Some(order) = order else { continue };
        let mut name = json!({ "kind": "other", "id": order });
        if let Some(s) = sender.as_deref().filter(|s| is_scheme(s)) {
            name["scheme"] = json!(s);
        }
        names.push(name);
    }
    Ok(Value::Array(names))
}

fn is_scheme(s: &str) -> bool {
    s.len() <= 32
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// What telco keeps after an erasure, per the stack's retention table: the periods run
/// from the end of the year a record was made, and no bill or entry of the customer is
/// newer than today.
fn retained(today: Date) -> Value {
    let until = |years: i32| {
        Date::from_calendar_date(today.year() + years, Month::December, 31)
            .map(iso)
            .unwrap_or_default()
    };
    json!([
        {
            "category": "invoices",
            "basis": "Art. 17(3)(b) GDPR with § 14b UStG, § 147 AO",
            "until": until(8),
        },
        {
            "category": "ledger",
            "basis": "Art. 17(3)(b) GDPR with § 147 AO, § 257 HGB",
            "until": until(10),
        },
    ])
}

/// Clears the customer's personal data from every table that holds it. The append-only
/// tables allow exactly these changes while `telco.erasure` is set in the transaction.
async fn clear(tx: &mut PgConnection, today: Date, customer: Uuid) -> Result<(), Problem> {
    sqlx::query("SELECT set_config('telco.erasure', 'on', true)")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE customers SET name = NULL, street = NULL, postcode = NULL, city = NULL, erased_on = $2
         WHERE id = $1",
    )
    .bind(customer)
    .bind(today)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE billing_accounts SET invoice_email = NULL, payment_method = 'transfer',
             mandate_reference = NULL, mandate_signed_on = NULL, iban = NULL
         WHERE customer_id = $1",
    )
    .bind(customer)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE migration_mandates SET reference = NULL
         WHERE account IN (SELECT id FROM billing_accounts WHERE customer_id = $1)",
    )
    .bind(customer)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE signups SET request = NULL
         WHERE order_reference IN (SELECT order_reference FROM contracts WHERE customer_id = $1)",
    )
    .bind(customer)
    .execute(&mut *tx)
    .await?;
    // The receipt repeats the declaration's name, contract text, reason and address.
    sqlx::query(
        r#"UPDATE cancellation_declarations
         SET declaration = declaration || '{"name":"","email":"","contract":"","reason":""}'::jsonb,
             receipt = regexp_replace(regexp_replace(receipt,
                 E'\nName: [^\n]*\nVertrag: [^\n]*\n', E'\nName: [gelöscht]\nVertrag: [gelöscht]\n'),
                 E'\nGrund: .*\nBestätigungsadresse: [^\n]*\n', E'\nGrund: [gelöscht]\nBestätigungsadresse: [gelöscht]\n')
         WHERE contract_id IN (SELECT id FROM contracts WHERE customer_id = $1)"#,
    )
    .bind(customer)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE appointment_evidence SET data = data - 'performer' - 'reason'
         WHERE case_id IN (SELECT c.id FROM appointment_cases c
                           JOIN billing_accounts a ON a.id = c.account WHERE a.customer_id = $1)
           AND (data -> 'performer' IS NOT NULL OR data -> 'reason' IS NOT NULL)",
    )
    .bind(customer)
    .execute(&mut *tx)
    .await?;
    // A replayable answer (24 hours) may repeat the name or the invoice address.
    sqlx::query("DELETE FROM idempotency WHERE position(convert_to($1, 'UTF8') IN body) > 0")
        .bind(customer.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT set_config('telco.erasure', '', true)")
        .execute(&mut *tx)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- another role's erasure

/// A reference in an `erasure@1` (`subject`, `also_known_as`), read tolerantly.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Reference {
    pub kind: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

const KINDS: [&str; 10] = [
    "party",
    "account",
    "contract",
    "lead",
    "occupancy",
    "job",
    "metering-point",
    "unit",
    "device",
    "other",
];

impl Reference {
    fn valid(&self) -> bool {
        KINDS.contains(&self.kind.as_str())
            && !self.id.trim().is_empty()
            && self.id.chars().count() <= 160
            && self.scheme.as_deref().is_none_or(is_scheme)
    }
}

/// Another role's `erasure@1`, read tolerantly: members the profile gains later are
/// ignored.
#[derive(Debug, Deserialize)]
pub struct Incoming {
    pub subject: Reference,
    #[serde(default)]
    pub also_known_as: Vec<Reference>,
    pub basis: String,
    #[serde(default)]
    pub client_reference: Option<String>,
}

impl Incoming {
    /// Refuses a document the confirmation could not answer.
    pub fn check(&self) -> Result<(), Problem> {
        if !self.subject.valid()
            || !self.also_known_as.iter().all(Reference::valid)
            || self.also_known_as.len() > 100
            || !BASES.contains(&self.basis.as_str())
        {
            return Err(Problem::invalid(
                "request.invalid",
                "the erasure@1 needs subject (kind, id), a basis of the profile, and at most 100 also_known_as",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, FromRow)]
struct Request {
    id: Uuid,
    sender: String,
    event_id: String,
    subject: Value,
    basis: String,
    reference: Option<String>,
    customers: Vec<Uuid>,
}

/// Takes another role's erasure: matches the customers whose hand-over `sender` made by
/// the event's references, erases them or answers why not yet, and returns the outcome
/// of the [`roles::CONFIRMED`] it emitted.
pub async fn receive(
    tx: &mut PgConnection,
    today: Date,
    sender: &str,
    event: &telco_events::envelope::CloudEvent,
    incoming: Incoming,
) -> Result<&'static str, Problem> {
    let ids: Vec<String> = std::iter::once(&incoming.subject)
        .chain(&incoming.also_known_as)
        .map(|r| r.id.clone())
        .collect();
    // Only the sender's own hand-overs: a role cannot erase a customer it did not bring.
    let customers: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT c.customer_id FROM contracts c
         JOIN signups s ON s.order_reference = c.order_reference
         WHERE s.sender = $1 AND c.order_reference = ANY($2) ORDER BY 1",
    )
    .bind(sender)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let id = Uuid::now_v7();
    // Only the request's own reference is published; telco never makes one up.
    let reference = incoming.client_reference.filter(|r| is_reference(r));
    let subject = serde_json::to_value(&incoming.subject).unwrap_or_default();
    sqlx::query(
        "INSERT INTO erasure_requests (id, sender, source, event_id, subject, basis, reference, customers, received_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(sender)
    .bind(event.source())
    .bind(event.id())
    .bind(&subject)
    .bind(&incoming.basis)
    .bind(&reference)
    .bind(&customers)
    .bind(today)
    .execute(&mut *tx)
    .await?;
    let request = Request {
        id,
        sender: sender.to_owned(),
        event_id: event.id().to_owned(),
        subject,
        basis: incoming.basis,
        reference,
        customers,
    };
    Ok(settle(tx, today, &request, true)
        .await?
        .unwrap_or("pending"))
}

/// Gives the final answer to every request answered `pending` that names `customer`,
/// once none of its customers has a running contract. Called where a contract ends.
pub async fn complete_pending(
    tx: &mut PgConnection,
    today: Date,
    customer: Uuid,
) -> Result<u32, Problem> {
    let requests: Vec<Request> = sqlx::query_as(
        "SELECT id, sender, event_id, subject, basis, reference, customers FROM erasure_requests r
         WHERE $1 = ANY(r.customers)
           AND EXISTS (SELECT FROM erasure_answers a WHERE a.request = r.id AND a.outcome = 'pending')
           AND NOT EXISTS (SELECT FROM erasure_answers a WHERE a.request = r.id AND a.outcome <> 'pending')
         ORDER BY id",
    )
    .bind(customer)
    .fetch_all(&mut *tx)
    .await?;
    let mut done = 0;
    for r in &requests {
        if settle(tx, today, r, false).await?.is_some() {
            done += 1;
        }
    }
    Ok(done)
}

/// Answers `r`: none-held, erased or retained; while a contract runs, `pending` once
/// (`first`) and nothing later. `None` when it stays pending.
async fn settle(
    tx: &mut PgConnection,
    today: Date,
    r: &Request,
    first: bool,
) -> Result<Option<&'static str>, Problem> {
    if r.customers.is_empty() {
        answer(tx, today, r, "none-held", None, None).await?;
        return Ok(Some("none-held"));
    }
    let mut by: Option<Date> = None;
    for c in &r.customers {
        by = by.max(running(tx, today, *c).await?);
    }
    if let Some(by) = by {
        if first {
            answer(tx, today, r, "pending", None, Some(by)).await?;
        }
        return Ok(None);
    }
    let actor = format!("inbox:{}", r.sender);
    let mut kept: Vec<Value> = Vec::new();
    for c in &r.customers {
        if let Outcome::Erased { erasure, .. } = erase_in(
            tx,
            today,
            *c,
            r.reference.as_deref().unwrap_or(&r.event_id),
            r.reference.as_deref(),
            &r.basis,
            &actor,
        )
        .await?
        {
            for entry in erasure.retained.as_array().into_iter().flatten() {
                match kept.iter_mut().find(|k| k["category"] == entry["category"]) {
                    Some(k) if k["until"].as_str() < entry["until"].as_str() => *k = entry.clone(),
                    Some(_) => {}
                    None => kept.push(entry.clone()),
                }
            }
        }
    }
    let outcome = if kept.is_empty() {
        "erased"
    } else {
        "retained"
    };
    answer(tx, today, r, outcome, Some(Value::Array(kept)), None).await?;
    Ok(Some(outcome))
}

async fn answer(
    tx: &mut PgConnection,
    today: Date,
    r: &Request,
    outcome: &'static str,
    retained: Option<Value>,
    expected_by: Option<Date>,
) -> Result<(), Problem> {
    let done_at: String = sqlx::query_scalar(
        "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(&mut *tx)
    .await?;
    let mut data = json!({
        "profile": "erasure@1",
        "subject": r.subject,
        "consumer": "telco",
        "done_at": done_at,
        "outcome": outcome,
    });
    // The stack's envelope: the subject is the erasure answered (its event's id), and
    // there is no partition key.
    let erasure =
        (r.event_id.len() <= 256 && !r.event_id.trim().is_empty()).then(|| r.event_id.clone());
    if let Some(e) = &erasure {
        data["erasure"] = json!(e);
    }
    if outcome == "retained" {
        data["retained"] = retained.unwrap_or_else(|| json!([]));
    }
    if let Some(by) = expected_by {
        data["expected_by"] = json!(iso(by));
    }
    let event = roles::emit(
        &mut *tx,
        RoleEvent {
            role: roles::CONFIRMED,
            subject: erasure,
            partitionkey: None,
            data,
            business_date: today,
        },
    )
    .await?;
    sqlx::query(
        "INSERT INTO erasure_answers (request, outcome, expected_by, answered_on, event)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(r.id)
    .bind(outcome)
    .bind(expected_by)
    .bind(today)
    .bind(event)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn references_are_the_stacks_client_references() {
        assert!(is_reference("DSAR-2026-0173"));
        assert!(is_reference("a b"));
        assert!(!is_reference(""));
        assert!(!is_reference(" x"));
        assert!(!is_reference("Lösch"));
        assert!(!is_reference(&"x".repeat(129)));
    }

    #[test]
    fn retention_runs_from_the_end_of_the_year() {
        let r = retained(date!(2026 - 12 - 04));
        assert_eq!(r[0]["until"], "2034-12-31");
        assert_eq!(r[1]["until"], "2036-12-31");
    }

    #[test]
    fn an_incoming_erasure_is_read_tolerantly() {
        let i: Incoming = serde_json::from_value(json!({
            "profile": "erasure@1", "subject": { "kind": "party", "id": "p-1", "scheme": "esales", "later": 1 },
            "basis": "request", "erased_at": "2026-12-04T09:00:00Z", "something_new": true
        }))
        .unwrap();
        assert!(i.check().is_ok());
        let bad: Incoming = serde_json::from_value(json!({
            "subject": { "kind": "person", "id": "p-1" }, "basis": "request"
        }))
        .unwrap();
        assert!(bad.check().is_err());
        let example: Incoming = serde_json::from_str(include_str!(
            "../../../schemas/profiles/erasure@1.example.json"
        ))
        .unwrap();
        assert!(example.check().is_ok());
        assert_eq!(example.also_known_as.len(), 3);
    }
}
