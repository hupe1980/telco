//! Payments the account system received for a prepaid balance, and those it took back.
//!
//! The receiver's feed says that a payment was booked for a contract, or taken back; the
//! payment itself says how much. A top-up or its reversal is stored with the feed's position
//! in one transaction and then sent to chargingd like every other booking of the balance, so
//! none is lost or counted twice.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use telco_core::money::minor_units;
use telco_core::period::{date_str, iso, parse_date};
use telco_service::problem::Problem;
use time::Date;
use uuid::Uuid;

use super::Receiver;

/// The events about payments.
const PAYMENTS: &str = "de.konto.payment.";
/// The event that says a payment was booked.
const BOOKED: &str = "de.konto.payment.booked";
/// The event that says a payment was taken back.
const RETURNED: &str = "de.konto.payment.returned";
/// The most pages of the feed one call reads.
const PAGES: usize = 20;
/// The largest answer that is read.
const ANSWER_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Page {
    events: Vec<Value>,
    next: i64,
}

/// A payment as the account system states it.
#[derive(Deserialize)]
struct Payment {
    contract: Option<String>,
    amount: Decimal,
    #[serde(with = "date_str")]
    date: Date,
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

/// Reads what the account system booked for prepaid balances, or took back, since the last
/// call and queues each payment as a top-up and each return as its reversal. Returns how many
/// are new. One instance reads at a time; without
/// a registered reference there is nothing to ask.
///
/// # Errors
///
/// When the database fails. An account system that does not answer is asked again next time.
pub async fn receive(pool: &PgPool, receiver: &Receiver, today: Date) -> Result<u32, Problem> {
    let mut queued = 0;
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
        let filter = json!([{"prefix": {"type": PAYMENTS}}]).to_string();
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
            let Some((account, id)) = ours(&event["data"]) else {
                continue;
            };
            if event["type"] == RETURNED {
                queued += returned(&mut tx, account, id, &event["data"], today).await?;
                continue;
            }
            if event["type"] != BOOKED {
                continue;
            }
            let payment: Payment = match ask(receiver, &["payments", id], &[]).await {
                Ok(payment) => payment,
                Err(Silent::Gone(_)) => {
                    tracing::error!(%account, "a booked top-up is unknown to the account system");
                    continue;
                }
                Err(Silent::Later(why)) => {
                    tracing::warn!(%why, "top-ups wait: a payment is not readable");
                    return Ok(queued);
                }
            };
            queued += queue(&mut tx, account, id, &payment, today).await?;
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

/// The account and the payment, if it was made for a prepaid balance of that account.
fn ours(data: &Value) -> Option<(Uuid, &str)> {
    let account: Uuid = data["account"].as_str()?.parse().ok()?;
    let payment = data["payment"].as_str()?;
    (data["contract"] == super::balance(account)).then_some((account, payment))
}

async fn queue(
    conn: &mut sqlx::PgConnection,
    account: Uuid,
    id: &str,
    payment: &Payment,
    today: Date,
) -> Result<u32, Problem> {
    let cents = minor_units(payment.amount).filter(|c| *c > 0);
    let (Some(cents), true) = (
        cents,
        payment.contract.as_deref() == Some(&*super::balance(account)),
    ) else {
        tracing::error!(%account, "a booked top-up has no amount to add");
        return Ok(0);
    };
    let enrolled: Option<Date> =
        sqlx::query_scalar("SELECT enrolled_on FROM prepaid_enrollments WHERE account = $1")
            .bind(account)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(enrolled) = enrolled else {
        tracing::error!(%account, "a top-up arrived for an account without a balance");
        return Ok(0);
    };
    // The bank's day, within the days the balance knows.
    let date = payment.date.min(today).max(enrolled);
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

/// Queues the reversal of a top-up the account system took back. A payment that never
/// reached the balance has nothing to take back.
async fn returned(
    conn: &mut sqlx::PgConnection,
    account: Uuid,
    id: &str,
    data: &Value,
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
    let on = data["on"]
        .as_str()
        .and_then(|d| parse_date(d).ok())
        .map_or(today, |d| d.min(today));
    let new = sqlx::query(
        "INSERT INTO prepaid_delivery (account, returned, body) VALUES ($1, $2, $3)
         ON CONFLICT (returned) DO NOTHING",
    )
    .bind(account)
    .bind(id)
    .bind(json!({"account": account, "payment": id, "date": iso(on),
        "reason": reason(data["reason"].as_str())}))
    .execute(conn)
    .await?;
    Ok(u32::try_from(new.rows_affected()).unwrap_or(1))
}

/// Why a payment was taken back, in the words of the balance's history.
fn reason(code: Option<&str>) -> String {
    match code
        .filter(|c| (1..=4).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        Some("NARR") => "Im Kontosystem zurückgenommen".to_owned(),
        Some(code) => format!("Von der Bank zurückgebucht ({code})"),
        None => "Im Kontosystem zurückgebucht".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_payment_for_the_accounts_own_balance_counts() {
        let account = Uuid::now_v7();
        let data = |contract: Value| json!({"account": account, "payment": "bank:1", "contract": contract});
        let own = data(json!(format!("telco:prepaid/{account}")));
        assert_eq!(ours(&own), Some((account, "bank:1")));
        for contract in [
            Value::Null,
            json!(format!("telco:contract/{account}")),
            json!(format!("telco:prepaid/{}", Uuid::now_v7())),
        ] {
            assert_eq!(ours(&data(contract)), None);
        }
    }

    #[test]
    fn the_feed_says_where_it_goes_on() {
        assert_eq!(resumes(&json!({"detail": "…", "next": 41})), Some(41));
        assert_eq!(resumes(&json!({"detail": "ab after=41 weiterlesen"})), None);
        assert_eq!(resumes(&Value::Null), None);
    }

    #[test]
    fn a_return_says_who_took_it_back() {
        assert_eq!(reason(Some("FRAD")), "Von der Bank zurückgebucht (FRAD)");
        assert_eq!(reason(Some("NARR")), "Im Kontosystem zurückgenommen");
        for odd in [None, Some(""), Some("<script>"), Some("FRAUD")] {
            assert_eq!(reason(odd), "Im Kontosystem zurückgebucht");
        }
    }
}
