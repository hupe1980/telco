//! Fund a test wallet from a booked CAMT payment.
use serde_json::{Value, json};
pub async fn wallet(c: &super::Ctx, account: &str) -> Value {
    reqwest::Client::new()
        .get(format!("{}/prepaid/wallets/{account}", c.accounting_url))
        .bearer_auth(super::TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

pub async fn fund(c: &super::Ctx, account: &str) {
    let http = reqwest::Client::new();
    let rf = wallet(c, account).await["rf"].as_str().unwrap().to_owned();
    let bank = include_str!("../../../../samples/bank/payment-camt054.xml")
        .replace("RF69RE2026000001", &rf);
    http.post(format!("{}/bank-imports", c.accounting_url))
        .bearer_auth(super::TOKEN)
        .header("content-type", "application/xml")
        .body(bank)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let review: Value = http
        .get(format!("{}/payment-review", c.accounting_url))
        .bearer_auth(super::TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    http.post(format!("{}/prepaid/top-ups", c.accounting_url))
        .bearer_auth(super::TOKEN)
        .json(&json!({"account":account,"receipt":review["items"][0]["id"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(wallet(c, account).await["available_cents"], 2000);
}
