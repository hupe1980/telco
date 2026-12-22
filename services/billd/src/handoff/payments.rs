//! What the account system says became of a prepaid balance's money: `payment-outcome@1`.
//!
//! The feed is asked for the shared profile alone, by its `dataschema`, never by the account
//! system's own event names. A `booked` outcome for the balance's own contract is a top-up of
//! the amount it states; a `returned` one takes that payment back. Each is stored with the
//! feed's position in one transaction and then sent to chargingd like every other booking of
//! the balance, so none is lost or counted twice.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use telco_core::money::minor_units;
use telco_core::period::{date_str, iso};
use telco_service::problem::Problem;
use time::Date;
use uuid::Uuid;

use super::Receiver;

/// The profile's identity; consumers route on it, exactly.
pub const OUTCOME: &str = "urn:open-utility-stack:payment-outcome:1";
/// The most pages of the feed one call reads.
const PAGES: usize = 20;
/// The largest answer that is read.
const ANSWER_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Page {
    events: Vec<Value>,
    next: i64,
}

/// A payment outcome as far as a balance needs it; every other member is ignored.
#[derive(Deserialize)]
struct Outcome {
    account: String,
    payment: String,
    state: String,
    direction: Option<String>,
    #[serde(with = "date_str")]
    on: Date,
    amount: Money,
    contract: Option<String>,
    rf_reference: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct Money {
    currency: String,
    value: String,
}

/// What one outcome means for a prepaid balance.
#[derive(Debug, PartialEq)]
enum Effect<'a> {
    /// Money arrived for the balance.
    TopUp {
        account: Uuid,
        payment: &'a str,
        cents: i64,
        rf: Option<&'a str>,
    },
    /// A payment was taken back.
    Return { account: Uuid, payment: &'a str },
    /// Nothing for a balance, and why.
    Skip(&'static str),
}

/// Reads an outcome. Only money that came in, for the account's own balance contract, in
/// euro, to the cent and above zero, can be a top-up; only money that came in can be returned.
fn effect(o: &Outcome) -> Effect<'_> {
    let Ok(account) = o.account.parse::<Uuid>() else {
        return Effect::Skip("not a billing account of telco");
    };
    if o.contract.as_deref() != Some(&*super::balance(account)) {
        return Effect::Skip("not for the account's prepaid balance");
    }
    if o.direction.as_deref().is_some_and(|d| d != "in") {
        return Effect::Skip("money that went out");
    }
    match o.state.as_str() {
        "booked" => {
            if o.amount.currency != "EUR" {
                return Effect::Skip("not in euro");
            }
            let cents = Decimal::from_str_exact(&o.amount.value)
                .ok()
                .and_then(minor_units)
                .filter(|c| *c > 0);
            match cents {
                Some(cents) => Effect::TopUp {
                    account,
                    payment: &o.payment,
                    cents,
                    rf: o.rf_reference.as_deref(),
                },
                None => Effect::Skip("no amount in whole cents above zero"),
            }
        }
        "returned" => Effect::Return {
            account,
            payment: &o.payment,
        },
        _ => Effect::Skip("a state that moves no balance"),
    }
}

/// Why the account system gave no answer to use.
enum Silent {
    /// Not now: ask again.
    Later(String),
    /// It does not have it, or no longer.
    Gone(Value),
}

async fn ask<T: serde::de::DeserializeOwned>(
    receiver: &Receiver,
    path: &[&str],
    query: &[(&str, &str)],
) -> Result<T, Silent> {
    let later = |why: &str| Silent::Later(why.to_owned());
    let mut url = reqwest::Url::parse(&receiver.base).map_err(|_| later("address"))?;
    url.path_segments_mut()
        .map_err(|()| later("address"))?
        .extend(path);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    let request = receiver.http.get(url).bearer_auth(&receiver.token);
    let mut response = request.send().await.map_err(|_| later("no answer"))?;
    let status = response.status();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| later("no answer"))? {
        if body.len() + chunk.len() > ANSWER_LIMIT {
            return Err(later("answer too large"));
        }
        body.extend_from_slice(&chunk);
    }
    match status.as_u16() {
        200 => serde_json::from_slice(&body).map_err(|_| later("unreadable answer")),
        404 | 410 => Err(Silent::Gone(
            serde_json::from_slice(&body).unwrap_or_default(),
        )),
        code => Err(Silent::Later(format!("answer {code}"))),
    }
}

/// Where the feed goes on after what it no longer keeps.
fn resumes(problem: &Value) -> Option<i64> {
    problem["next"].as_i64()
}

/// Reads the payment outcomes since the last call and queues each top-up of a prepaid balance
/// and each return of one. Returns how many are new. One instance reads at a time; without a
/// registered reference there is nothing to ask.
///
/// # Errors
///
/// When the database fails. An account system that does not answer is asked again next time.
pub async fn receive(pool: &PgPool, receiver: &Receiver, today: Date) -> Result<u32, Problem> {
    let mut queued = 0;
    let filter = json!([{"exact": {"dataschema": OUTCOME}}]).to_string();
    for _ in 0..PAGES {
        let mut tx = telco_service::provenance::begin(pool).await?;
        let position: Option<i64> = sqlx::query_scalar(
            "SELECT next FROM payment_feed WHERE EXISTS (
                 SELECT FROM handoffs WHERE kind = 'reference' AND state = 'accepted')
             FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(after) = position else {
            return Ok(queued);
        };
        let query = [("after", &*after.to_string()), ("filter", &filter)];
        let page: Page = match ask(receiver, &["feed"], &query).await {
            Ok(page) => page,
            Err(Silent::Later(why)) => {
                tracing::warn!(%why, "top-ups wait: the account system's feed is not readable");
                return Ok(queued);
            }
            Err(Silent::Gone(problem)) => {
                let Some(next) = resumes(&problem).filter(|n| *n > after) else {
                    tracing::error!(
                        after,
                        "top-ups wait: the feed does not say where it goes on"
                    );
                    return Ok(queued);
                };
                // Nothing was booked for us before the first reference was registered.
                if after > 0 {
                    tracing::error!(
                        after,
                        next,
                        "the feed no longer keeps some payments: enter missing top-ups by hand"
                    );
                }
                Page {
                    events: Vec::new(),
                    next,
                }
            }
        };
        for event in &page.events {
            if event["dataschema"] != OUTCOME {
                continue;
            }
            let Ok(outcome) = Outcome::deserialize(&event["data"]) else {
                // Its content stays out of the log: one bad document must not stall the rest.
                tracing::error!(after, "a payment outcome that does not parse is skipped");
                continue;
            };
            queued += match effect(&outcome) {
                Effect::TopUp {
                    account,
                    payment,
                    cents,
                    rf,
                } => queue(&mut tx, account, payment, cents, rf, outcome.on, today).await?,
                Effect::Return { account, payment } => {
                    let reason = reason(outcome.reason.as_deref());
                    returned(&mut tx, account, payment, outcome.on, &reason, today).await?
                }
                Effect::Skip(why) => {
                    tracing::debug!(why, "a payment outcome moves no prepaid balance");
                    0
                }
            };
        }
        sqlx::query("UPDATE payment_feed SET next = $1")
            .bind(page.next.max(after))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if page.next <= after {
            break;
        }
    }
    Ok(queued)
}

/// Queues a top-up of `cents` for the balance, once per payment. A reference the outcome
/// names must be the one registered for this balance.
async fn queue(
    conn: &mut sqlx::PgConnection,
    account: Uuid,
    id: &str,
    cents: i64,
    rf: Option<&str>,
    on: Date,
    today: Date,
) -> Result<u32, Problem> {
    let enrolled: Option<(Date, Option<String>)> = sqlx::query_as(
        "SELECT e.enrolled_on, (SELECT h.batch->0->>'rf' FROM handoffs h WHERE h.kind = 'reference'
                AND h.billing_account_id = e.account AND h.state = 'accepted')
         FROM prepaid_enrollments e WHERE e.account = $1",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((enrolled, registered)) = enrolled else {
        tracing::error!(%account, "a top-up arrived for an account without a balance");
        return Ok(0);
    };
    if rf.is_some_and(|rf| registered.as_deref() != Some(rf)) {
        tracing::error!(%account, "a top-up names a reference the balance never registered");
        return Ok(0);
    }
    // The bank's day, within the days the balance knows.
    let date = on.min(today).max(enrolled);
    let new = sqlx::query(
        "INSERT INTO prepaid_delivery (account, payment, body) VALUES ($1, $2, $3)
         ON CONFLICT (payment) DO NOTHING",
    )
    .bind(account)
    .bind(id)
    .bind(json!({"account": account, "payment": id, "amount_cents": cents, "date": iso(date)}))
    .execute(conn)
    .await?;
    Ok(u32::try_from(new.rows_affected()).unwrap_or(1))
}

/// Queues the reversal of a top-up the account system took back; chargingd takes back what
/// that payment brought. A payment that never reached the balance has nothing to take back.
async fn returned(
    conn: &mut sqlx::PgConnection,
    account: Uuid,
    id: &str,
    on: Date,
    reason: &str,
    today: Date,
) -> Result<u32, Problem> {
    let topped_up: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM prepaid_delivery WHERE account = $1 AND payment = $2)",
    )
    .bind(account)
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    if !topped_up {
        tracing::warn!(%account, "a payment taken back never reached the balance");
        return Ok(0);
    }
    let new = sqlx::query(
        "INSERT INTO prepaid_delivery (account, returned, body) VALUES ($1, $2, $3)
         ON CONFLICT (returned) DO NOTHING",
    )
    .bind(account)
    .bind(id)
    .bind(json!({"account": account, "payment": id, "date": iso(on.min(today)), "reason": reason}))
    .execute(conn)
    .await?;
    Ok(u32::try_from(new.rows_affected()).unwrap_or(1))
}

/// Why a payment was taken back, in the words of the balance's history: the ISO 20022 return
/// code in plain German, the code in brackets, as EPC135-18 (credit transfers) and EPC173-14
/// (direct debits) use them. Nothing the account system wrote reaches a page.
fn reason(code: Option<&str>) -> String {
    let words = match code.unwrap_or_default() {
        "NARR" => return "Im Kontosystem zurückgenommen".to_owned(),
        "AC01" => "IBAN fehlerhaft",
        "AC04" => "Konto aufgelöst",
        "AC06" => "Konto gesperrt",
        "AG01" => "auf diesem Konto nicht zulässig",
        "AM04" => "Deckung unzureichend",
        "AM05" | "DUPL" => "doppelte Zahlung",
        "BE04" => "Anschrift des Empfängers fehlt",
        "CUST" => "auf Wunsch des Zahlers",
        "FRAD" => "Verdacht auf Betrug",
        "MD06" => "Erstattung verlangt",
        "MD07" => "Kontoinhaber verstorben",
        "FOCR" => "nach Rückruf des Zahlers",
        "MS02" => "auf Veranlassung des Empfängers",
        "MS03" => "ohne Angabe von Gründen",
        "RR01" | "RR02" | "RR03" | "RR04" => "aus aufsichtsrechtlichen Gründen",
        "SL01" => "Dienst der Bank",
        "TECH" => "technischer Fehler",
        _ => return "Im Kontosystem zurückgebucht".to_owned(),
    };
    format!(
        "Von der Bank zurückgebucht: {words} ({})",
        code.unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(account: Uuid, change: &Value) -> Outcome {
        let mut o = json!({"profile": "payment-outcome@1", "client_reference": "o-1",
            "account": account.to_string(), "payment": "bank:1", "state": "booked", "direction": "in",
            "on": "2026-11-05", "amount": {"currency": "EUR", "value": "20.00", "scale": 2},
            "contract": format!("telco:prepaid/{account}"), "rf_reference": "RF18539007547034",
            "settled": [], "a member a later version adds": true});
        for (k, v) in change.as_object().unwrap() {
            o[k] = v.clone();
        }
        Outcome::deserialize(&o).unwrap()
    }

    #[test]
    fn only_money_in_for_the_accounts_own_balance_tops_it_up() {
        let account = Uuid::now_v7();
        assert_eq!(
            effect(&outcome(account, &json!({}))),
            Effect::TopUp {
                account,
                payment: "bank:1",
                cents: 2000,
                rf: Some("RF18539007547034")
            }
        );
        for (change, why) in [
            (
                json!({"contract": null}),
                "not for the account's prepaid balance",
            ),
            (
                json!({"contract": format!("telco:contract/{account}")}),
                "not for the account's prepaid balance",
            ),
            (
                json!({"contract": format!("telco:prepaid/{}", Uuid::now_v7())}),
                "not for the account's prepaid balance",
            ),
            (
                json!({"account": "VK-1000456"}),
                "not a billing account of telco",
            ),
            (json!({"direction": "out"}), "money that went out"),
            (
                json!({"amount": {"currency": "CHF", "value": "20.00", "scale": 2}}),
                "not in euro",
            ),
            (
                json!({"amount": {"currency": "EUR", "value": "0.00", "scale": 2}}),
                "no amount in whole cents above zero",
            ),
            (
                json!({"amount": {"currency": "EUR", "value": "1.005", "scale": 3}}),
                "no amount in whole cents above zero",
            ),
            (
                json!({"amount": {"currency": "EUR", "value": "1e3", "scale": 2}}),
                "no amount in whole cents above zero",
            ),
            (
                json!({"state": "released"}),
                "a state that moves no balance",
            ),
            (
                json!({"state": "paid_out"}),
                "a state that moves no balance",
            ),
            (
                json!({"state": "set_off", "direction": null}),
                "a state that moves no balance",
            ),
        ] {
            assert_eq!(
                effect(&outcome(account, &change)),
                Effect::Skip(why),
                "{change}"
            );
        }
        // Without a reference the contract alone ties it; with one, `queue` compares it.
        assert!(matches!(
            effect(&outcome(account, &json!({"rf_reference": null}))),
            Effect::TopUp { rf: None, .. }
        ));
    }

    #[test]
    fn a_return_names_the_payment_of_money_that_came_in() {
        let account = Uuid::now_v7();
        let back = outcome(account, &json!({"state": "returned", "reason": "FRAD"}));
        assert_eq!(
            effect(&back),
            Effect::Return {
                account,
                payment: "bank:1"
            }
        );
        let payout = outcome(account, &json!({"state": "returned", "direction": "out"}));
        assert_eq!(effect(&payout), Effect::Skip("money that went out"));
    }

    #[test]
    fn the_feed_says_where_it_goes_on() {
        assert_eq!(resumes(&json!({"detail": "…", "next": 41})), Some(41));
        assert_eq!(resumes(&json!({"detail": "ab after=41 weiterlesen"})), None);
        assert_eq!(resumes(&Value::Null), None);
    }

    #[test]
    fn a_return_says_why_in_words_and_never_in_the_senders() {
        assert_eq!(
            reason(Some("FRAD")),
            "Von der Bank zurückgebucht: Verdacht auf Betrug (FRAD)"
        );
        assert_eq!(
            reason(Some("AC04")),
            "Von der Bank zurückgebucht: Konto aufgelöst (AC04)"
        );
        assert_eq!(reason(Some("NARR")), "Im Kontosystem zurückgenommen");
        assert_eq!(
            reason(Some("FOCR")),
            "Von der Bank zurückgebucht: nach Rückruf des Zahlers (FOCR)"
        );
        for odd in [
            None,
            Some(""),
            Some("<script>"),
            Some("FRAUD"),
            Some("ZZ99"),
            Some("frad"),
        ] {
            assert_eq!(reason(odd), "Im Kontosystem zurückgebucht");
        }
    }
}
