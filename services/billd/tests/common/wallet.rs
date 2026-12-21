//! A prepaid balance at chargingd.
use serde_json::{Value, json};
pub async fn wallet(c: &super::Ctx, account: &str) -> Value {
    reqwest::Client::new()
        .get(format!("{}/prepaid/wallets/{account}", c.charging_url))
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

/// Enters the payment the account system received as a top-up of 20 €.
pub async fn fund(c: &super::Ctx, account: &str) {
    reqwest::Client::new()
        .post(format!("{}/prepaid/top-ups", c.charging_url))
        .bearer_auth(super::TOKEN)
        .json(&json!({"account": account, "payment": "camt-0001",
            "amount_cents": 2000, "date": telco_core::period::iso(c.today())}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(wallet(c, account).await["available_cents"], 2000);
}

/// Sends billd's rated use to the balance now.
pub async fn deliver(c: &super::Ctx) {
    billd::prepaid::deliver(&c.pool, c.billd_state.chargingd.as_ref().unwrap())
        .await
        .unwrap();
    let errors: Vec<String> =
        sqlx::query_scalar("SELECT error FROM prepaid_delivery WHERE error IS NOT NULL")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert!(errors.is_empty(), "{errors:?}");
}
