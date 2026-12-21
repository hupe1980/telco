//! What contractd writes to the customer, and which address the next month carries.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};
use time::macros::date;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

const FIBRE: &str = "example-fibre@2026-11";

/// Customer, account (with `account` fields), approved 24-month contract and an active
/// subscription. Returns (account, contract, subscription).
async fn signup(
    c: &common::Ctx,
    consumer: bool,
    account: Value,
    plan: &str,
    book: &str,
) -> (String, String, String) {
    let (s, cust) = c
        .call(
            "POST",
            "/customers",
            Some(json!({
                "name": if consumer { "Erika Mustermann" } else { "Musterbau GmbH" },
                "street": "Hauptstr. 1", "postcode": "12345", "city": "Musterstadt",
                "consumer": consumer, "salutation": "sie"
            })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{cust}");
    let mut body = account;
    body["customer"] = cust["id"].clone();
    let (s, acc) = c.call("POST", "/billing-accounts", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{acc}");
    let (s, k) = c.call("POST", "/contracts", Some(json!({
        "customer": cust["id"], "billing_account": acc["id"], "start": "2026-10-01",
        "initial_months": 24, "notice_months": 1, "renews": true, "summary_before_conclusion": false
    }))).await;
    assert_eq!(s, StatusCode::CREATED, "{k}");
    let contract = k["id"].as_str().unwrap().to_owned();
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (s, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Glasfaser-Anschluss", "plan": plan, "book_version": book })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sub}");
    let sid = sub["id"].as_str().unwrap().to_owned();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/activation"),
            Some(json!({ "on": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    (acc["id"].as_str().unwrap().to_owned(), contract, sid)
}

async fn bills(c: &common::Ctx, account: &str) -> Vec<Value> {
    let (s, v) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array().unwrap().clone()
}

#[tokio::test]
async fn the_renewal_notice_leads_with_the_last_day_to_cancel() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, contract, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2028 - 07 - 15)).await;
    let (s, media, _, page) = c
        .bytes(&format!("/contracts/{contract}/renewal-notice/html"))
        .await;
    assert_eq!(
        (s, media.as_str()),
        (StatusCode::OK, "text/html; charset=utf-8")
    );
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("muss Ihre Kündigung spätestens am 31.08.2028 bei uns eingehen"));
    assert!(page.contains("Guten Tag Erika Mustermann,"));
    let (s, media, _, pdf) = c
        .bytes(&format!("/contracts/{contract}/renewal-notice/pdf"))
        .await;
    assert_eq!((s, media.as_str()), (StatusCode::OK, "application/pdf"));
    assert!(pdf.starts_with(b"%PDF"));
    c.set_today(date!(2028 - 09 - 01)).await;
    let (s, v) = c
        .call(
            "GET",
            &format!("/contracts/{contract}/renewal-notice/html"),
            None,
        )
        .await;
    assert_eq!(
        (s, v["code"].as_str(), v["rule"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("letter.not-applicable"),
            Some("DE-TKG-56-3-notice")
        )
    );
    c.finish().await;
}

#[tokio::test]
async fn changes_after_signup_reach_the_account_system_and_no_closed_month() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let october = bills(&c, &account).await[0].clone();
    let (_, acc) = c
        .call("GET", &format!("/billing-accounts/{account}"), None)
        .await;
    let customer = acc["customer_id"].as_str().unwrap().to_owned();
    // A future move is refused: a change takes effect when it is recorded.
    let (s, p) = c
        .call(
            "POST",
            &format!("/customers/{customer}/address"),
            Some(json!({ "street": "Neuer Weg 9", "postcode": "12345", "city": "Musterstadt", "from": "2026-12-01" })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("request.invalid"))
    );
    let (s, _) = c
        .call(
            "POST",
            &format!("/customers/{customer}/address"),
            Some(json!({ "street": "Neuer Weg 9", "postcode": "12345", "city": "Musterstadt", "from": "2026-10-20" })),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "2026-10-20 is after today (05.10.)"
    );
    let (s, moved) = c
        .call(
            "POST",
            &format!("/customers/{customer}/address"),
            Some(json!({ "street": "Neuer Weg 9", "postcode": "12345", "city": "Musterstadt", "from": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{moved}");
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    let types: Vec<&str> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    assert!(types.contains(&"de.telco.customer.moved"));
    let facts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM facts WHERE actor = 'api' AND kind = 'customer-moved'",
    )
    .fetch_one(&c.contracts)
    .await
    .unwrap();
    assert_eq!(facts, 1, "only the accepted change is a fact");
    // The account system learns the new address before the next month arrives.
    let street = || {
        c.accounts.holders.lock().unwrap()[&account].last().unwrap()["postal_address"].to_string()
    };
    assert!(street().contains("Hauptstr."), "{}", street());
    c.set_today(date!(2026 - 11 - 01)).await;
    assert!(street().contains("Neuer Weg"), "{}", street());
    assert_eq!(bills(&c, &account).await[0], october, "October is closed");
    c.finish().await;
}
