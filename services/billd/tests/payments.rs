//! A notification and statement share the same bank transaction identity.
mod common;
use serde_json::{Value, json};
use time::macros::date;
use uuid::Uuid;

#[tokio::test]
async fn one_transfer_in_two_messages_posts_once() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let client = reqwest::Client::new();
    let bookings = format!("{}/bookings", c.accounting_url);
    let bank = format!("{}/bank-imports", c.accounting_url);
    let account = Uuid::now_v7();
    let bill = Uuid::now_v7();
    let draft = json!({"bill":bill,"account":account,"gross":"30.35","draft":{
        "key":"RE-2026-000001","reference":"RE-2026-000001","kind":"invoice","date":"2026-11-01",
        "sha256":"0".repeat(64),"postings":[
        {"account":telco_service::finance::receivable(account),"side":"debit","amount":"30.35"},
        {"account":telco_service::finance::REVENUE,"side":"credit","amount":"30.35"}]}});
    assert_eq!(
        client
            .post(&bookings)
            .bearer_auth(common::TOKEN)
            .json(&draft)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    client
        .post(bookings)
        .bearer_auth("test-booking-token")
        .json(&draft)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let import = |xml: String| {
        client
            .post(&bank)
            .bearer_auth(common::TOKEN)
            .header("Content-Type", "application/xml")
            .body(xml)
            .send()
    };
    assert_eq!(
        import(" ".repeat(2 * 1024 * 1024 + 1))
            .await
            .unwrap()
            .status(),
        413
    );
    let notification = include_str!("../../../samples/bank/payment-camt054.xml");
    let statement = include_str!("../../../samples/bank/payment-camt053.xml");
    let (a, b) = tokio::join!(import(notification.into()), import(statement.into()));
    let a: Value = a.unwrap().error_for_status().unwrap().json().await.unwrap();
    let b: Value = b.unwrap().error_for_status().unwrap().json().await.unwrap();
    for key in ["matched", "duplicates"] {
        assert_eq!(a[key].as_u64().unwrap() + b[key].as_u64().unwrap(), 1);
    }
    assert_eq!(
        import(notification.replace("20.00", "21.00"))
            .await
            .unwrap()
            .status(),
        409
    );
    let unassigned: Value = import(
        notification
            .replace("DEMO-BANK-001", "DEMO-BANK-002")
            .replace("RF69RE2026000001", "unstructured"),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(unassigned["review"], 1);
    let review: Value = client
        .get(format!("{}/payment-review", c.accounting_url))
        .bearer_auth(common::TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(review["items"][0]["reason"], "no-unique-reference");
    let settlement = c.settlement(&bill.to_string()).await;
    assert_eq!(settlement["open"], "10.35");
    assert_eq!(settlement["payments"].as_array().unwrap().len(), 1);
    assert_eq!(
        accountingd::ledger::balance(&c.ledger, account)
            .await
            .unwrap(),
        telco_core::Decimal::new(1035, 2)
    );
    c.finish().await;
}

#[tokio::test]
async fn concurrent_appointment_credits_reduce_the_account_once_and_preserve_the_invoice() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let client = reqwest::Client::new();
    let account = Uuid::now_v7();
    let invoice = Uuid::now_v7();
    let case = Uuid::now_v7();
    let award = json!({
        "id":case, "subscription":Uuid::now_v7(), "account":account, "amount":"12.00",
        "approved_on":"2026-11-04", "rule":telco_core::rules::TKG_58_4_APPOINTMENT.id,
    });
    let credit = format!("{}/appointment-credits", c.accounting_url);
    let post =
        |token: &str, body: &Value| client.post(&credit).bearer_auth(token).json(body).send();
    client.post(format!("{}/bookings", c.accounting_url)).bearer_auth("test-booking-token")
        .json(&json!({"bill":invoice,"account":account,"gross":"60.00","draft":{
            "key":"RE-2026-000001","reference":"RE-2026-000001","kind":"invoice","date":"2026-11-01",
            "sha256":"0".repeat(64),"postings":[
            {"account":telco_service::finance::receivable(account),"side":"debit","amount":"60.00"},
            {"account":telco_service::finance::REVENUE,"side":"credit","amount":"60.00"}]}}))
        .send().await.unwrap().error_for_status().unwrap();
    assert_eq!(post(common::TOKEN, &award).await.unwrap().status(), 403);
    let (first, second) = tokio::join!(
        post("test-booking-token", &award),
        post("test-booking-token", &award)
    );
    assert_eq!(first.unwrap().status(), 204);
    assert_eq!(second.unwrap().status(), 204);
    let mut changed = award.clone();
    changed["amount"] = json!("19.99");
    assert_eq!(
        post("test-booking-token", &changed).await.unwrap().status(),
        409
    );
    changed["amount"] = json!("12.001");
    assert_eq!(
        post("test-booking-token", &changed).await.unwrap().status(),
        422
    );
    let receipt: Value = client
        .get(format!("{credit}/{case}"))
        .bearer_auth(common::TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(receipt["reference"], format!("ET-{case}"));
    assert_eq!(receipt["amount"], "12.00");
    assert_eq!(receipt["account"], account.to_string());
    assert_eq!(c.settlement(&invoice.to_string()).await["open"], "60.00");
    assert_eq!(
        accountingd::ledger::balance(&c.ledger, account)
            .await
            .unwrap(),
        telco_core::Decimal::new(4800, 2)
    );
    c.ledger.audit().await.unwrap();
    c.finish().await;
}
