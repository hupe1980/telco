//! Who an account's bills go to (`account-holder@1`), stated to the account system.
//!
//! The name and address go out over REST and are kept nowhere else: the queue holds only
//! which version of the account a statement is about, and the document is composed when it
//! is sent. A handover stays for years; a customer's name must be erasable.

use serde_json::{Value, json};
use sqlx::PgConnection;
use telco_core::period::iso;
use telco_service::problem::Problem;
use time::Date;
use uuid::Uuid;

use crate::projection::Account;

/// The version of an account's statement: the event that last changed it, and how many of
/// its contracts are concluded.
const MARK: &str = "SELECT a.source_event || ':' || count(*) AS mark, count(*) AS concluded
     FROM contracts c WHERE c.billing_account_id = a.id AND c.state IN ('effective', 'ended')";

/// Queues a statement for each account (or only `account`) that has none of its current
/// version. An erased customer has no name to state.
pub(crate) async fn state(
    conn: &mut PgConnection,
    today: Date,
    account: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO handoffs (id, billing_account_id, kind, reference, lines, batch, net, vat, gross, created_on)
         SELECT gen_random_uuid(), a.id, 'holder', 'empfaenger/' || a.id || '/' || COALESCE(l.version, 0) + 1,
                '[]', jsonb_build_object('mark', m.mark, 'version', COALESCE(l.version, 0) + 1), 0, 0, 0, $1
         FROM accounts a
         CROSS JOIN LATERAL ({MARK}) m
         LEFT JOIN LATERAL (
             SELECT h.batch->>'mark' AS mark, (h.batch->>'version')::int AS version FROM handoffs h
             WHERE h.billing_account_id = a.id AND h.kind = 'holder' ORDER BY h.seq DESC LIMIT 1) l ON true
         WHERE a.name <> '' AND m.concluded > 0 AND l.mark IS DISTINCT FROM m.mark
           AND ($2::uuid IS NULL OR a.id = $2)
         ORDER BY a.id
         ON CONFLICT (reference) DO NOTHING"
    )))
    .bind(today)
    .bind(account)
    .execute(&mut *conn)
    .await?;
    // Corrected at its source, a refused statement is outdated: it goes back in line to be
    // dropped, and nobody has to click it away.
    sqlx::query(
        "UPDATE handoffs h SET state = 'waiting' WHERE h.kind = 'holder' AND h.state = 'refused'
           AND EXISTS (SELECT FROM handoffs n WHERE n.billing_account_id = h.billing_account_id
                       AND n.kind = 'holder' AND n.seq > h.seq)",
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The statement as it is sent now, or `None` when its version is outdated or the customer
/// is erased: the next pass states the current one, if there is any.
pub(super) async fn document(
    conn: &mut PgConnection,
    account: Uuid,
    reference: &str,
    queued: &Value,
    valid_from: Date,
) -> Result<Option<Value>, Problem> {
    let mark: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT m.mark FROM accounts a CROSS JOIN LATERAL ({MARK}) m WHERE a.id = $1"
    )))
    .bind(account)
    .fetch_one(&mut *conn)
    .await?;
    let holder: Account = sqlx::query_as("SELECT * FROM accounts WHERE id = $1")
        .bind(account)
        .fetch_one(&mut *conn)
        .await?;
    if queued["mark"] != json!(mark) || holder.name.is_empty() {
        return Ok(None);
    }
    let contracts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contracts WHERE billing_account_id = $1 AND state IN ('effective', 'ended') ORDER BY id",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Some(compose(&holder, &contracts, reference, valid_from)))
}

fn compose(a: &Account, contracts: &[Uuid], reference: &str, valid_from: Date) -> Value {
    // telco keeps a person's name as one text, so it goes whole: splitting it would guess.
    let party = if a.consumer {
        json!({"kind": "individual", "full_name": a.name})
    } else {
        let mut p = json!({"kind": "organization", "name": a.name});
        if let Some(vat_id) = &a.vat_id {
            p["vat_id"] = json!(vat_id);
        }
        p
    };
    let contracts: Vec<String> = contracts
        .iter()
        .map(|c| format!("telco:contract/{c}"))
        .collect();
    let mut d = json!({
        "profile": "account-holder@1",
        "client_reference": reference,
        "producer": "telco",
        "holder": format!("telco:holder/{}", a.id),
        "party": party,
        "contracts": contracts,
        "postal_address": {
            "street": a.street,
            "postal_code": a.postcode,
            "city": a.city,
            "country": a.country,
        },
        "delivery": delivery(a),
        "language": "de",
        "valid_from": iso(valid_from),
    });
    if let Some(email) = &a.invoice_email {
        d["contact"] = json!({"email": email});
    }
    d
}

/// PEPPOL where the account has an id or a Leitweg-ID, else e-mail, else post.
fn delivery(a: &Account) -> Value {
    match telco_core::delivery::peppol_participant(
        a.peppol_id.as_deref(),
        a.buyer_reference.as_deref(),
    ) {
        Some(id) => json!({"channel": "peppol", "peppol_id": id}),
        None if a.invoice_email.is_some() => match a.invoice_email_since {
            Some(day) => json!({"channel": "email", "consented_on": iso(day)}),
            None => json!({"channel": "email"}),
        },
        None => json!({"channel": "post"}),
    }
}
