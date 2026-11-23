//! `GET /quote`: what a plan will cost before anyone signs — the same composition a seal
//! runs, readable by a read key, storing nothing.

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

#[tokio::test]
async fn a_quote_answers_the_first_bill_the_next_and_the_steps() {
    let c = ctx!(date!(2026 - 11 - 20));
    let (s, q) = c
        .call(
            "GET",
            "/quote?plan=example-fibre@2026-11/glasfaser-1000&start=2026-12-05",
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{q}");
    assert_eq!(q["plan"], "example-fibre@2026-11/glasfaser-1000");
    assert_eq!(q["first"]["period"], "2026-12");
    assert_eq!(q["next"]["gross"], "29.97");
    assert_eq!(
        q["steps"][1],
        json!({ "from": "2027-03", "gross": "59.97" })
    );
    assert!(
        q["sentence"]
            .as_str()
            .unwrap()
            .contains("ab März 2027 59,97 €"),
        "{q}"
    );
    // Default start: today, by the clock.
    let (_, today) = c
        .call(
            "GET",
            "/quote?plan=example-fibre@2026-11/glasfaser-1000",
            None,
        )
        .await;
    assert_eq!(today["start"], "2026-11-20");

    let (s, p) = c
        .call("GET", "/quote?plan=example-fibre/glasfaser-1000", None)
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("input.invalid")),
        "{p}"
    );
    let (s, p) = c
        .call(
            "GET",
            "/quote?plan=example-fibre@2026-11/glasfaser-9000",
            None,
        )
        .await;
    assert_eq!(p["code"], json!("rate.unknown-plan"), "{s}");
    let (s, _) = c
        .call(
            "GET",
            "/quote?plan=example-fibre@1999-01/glasfaser-1000",
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // A quote stores nothing.
    let bills: i64 = sqlx::query_scalar("SELECT count(*) FROM bills")
        .fetch_one(&c.owner)
        .await
        .unwrap();
    assert_eq!(bills, 0);
    c.finish().await;
}

#[tokio::test]
async fn the_quote_is_what_the_seals_bill() {
    let c = ctx!(date!(2026 - 10 - 01));
    let plan = "example-fibre@2026-11/glasfaser-1000";
    let (_, quote) = c
        .call("GET", &format!("/quote?plan={plan}&start=2026-10-05"), None)
        .await;
    // The sale, as a shop makes it.
    let (s, sale) = c
        .call(
            "POST",
            "/signups",
            Some(json!({
                "order_reference": "SHOP-SC-1",
                "concluded_on": "2026-10-01",
                "customer": { "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
                              "city": "Musterstadt", "consumer": true, "salutation": "sie" },
                "account": { "invoice_email": "erika@example.org" },
                "contract": { "start": "2026-10-01", "initial_months": 24, "notice_months": 1, "renews": true,
                              "summary_before_conclusion": false, "approved_on": "2026-10-01" },
                "subscriptions": [{ "product": "Glasfaser 1000", "plan": plan }]
            })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sale}");
    let account = sale["billing_account"]["id"].as_str().unwrap().to_owned();
    let sub = sale["subscriptions"][0]["id"].as_str().unwrap().to_owned();
    c.set_today(date!(2026 - 10 - 05)).await;
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sub}/activation"),
            Some(json!({ "on": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    c.set_today(date!(2026 - 11 - 01)).await;
    let (_, bills) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    let sealed: Vec<Value> = bills
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["gross"].clone())
        .collect();
    assert_eq!(
        sealed,
        [
            quote["first"]["gross"].clone(),
            quote["next"]["gross"].clone()
        ],
        "{bills}"
    );
    c.finish().await;
}
