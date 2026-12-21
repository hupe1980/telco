//! A carrier receipt reaches the closed wholesale month through the real service boundary.
mod common;

use common::Ctx;
use serde_json::{Value, json};
use time::macros::date;

const QEB: &str = include_str!("../../../samples/spri/qeb.xml");
const ABM: &str = include_str!("../../../samples/spri/abm.xml");
const ERLM: &str = include_str!("../../../samples/spri/erlm.xml");
const STORNO: &str = include_str!("../../../samples/spri/storno.xml");

async fn receipt(c: &Ctx, carrier: &str, xml: &str) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{}/carrier-messages", c.contractd_url))
        .bearer_auth(format!("{carrier}-gateway-test-token"))
        .header("content-type", "application/xml")
        .body(xml.to_owned())
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}

async fn sale(c: &Ctx, reference: &str) -> (String, String) {
    let (status, sale) = c.call("POST","/signups",Some(json!({
      "order_reference":reference,"concluded_on":"2027-03-01",
      "customer":{"name":"Carrier GmbH","street":"Testweg 1","postcode":"12345","city":"Berlin","consumer":false,"salutation":"sie"},
      "account":{"invoice_email":"rechnung@example.org","vat_id":"DE123456789","buyer_reference":"Carrier"},
      "contract":{"start":"2027-03-01","initial_months":12,"notice_months":1,"renews":true,"summary_before_conclusion":true},
      "subscriptions":[{"product":"Bitstrom","plan":"example-business@2026-11/bitstrom"}]
    }))).await;
    assert_eq!(status, 201, "{sale}");
    let sub = sale["subscriptions"][0]["id"].as_str().unwrap();
    let binding = json!({"subscription":sub,"carrier":"north","customer_number":"4711","reference":reference,"requested_for":"2027-03-01"});
    for _ in 0..2 {
        let (status, v) = c
            .call("POST", "/carrier-orders", Some(binding.clone()))
            .await;
        assert_eq!(status, 200, "{v}");
    }
    (
        sub.into(),
        sale["billing_account"]["id"].as_str().unwrap().into(),
    )
}

#[tokio::test]
async fn carrier_completion_and_cancellation_reach_the_billing_boundary() {
    let Some(c) = common::ctx(date!(2027 - 03 - 01)).await else {
        return;
    };
    let (sub, account) = sale(&c, "SB-2027-0001").await;
    let (voided, other_account) = sale(&c, "SB-2027-0002").await;
    assert_eq!(
        c.raw(
            "GET",
            "/carrier-orders",
            None,
            Some("south-gateway-test-token")
        )
        .await
        .1,
        json!([])
    );
    let page = c
        .raw(
            "GET",
            &format!("/carrier-orders?before={voided}"),
            None,
            Some("north-gateway-test-token"),
        )
        .await;
    assert_eq!(page.0, 200);
    assert_eq!(page.1.as_array().unwrap().len(), 1);
    assert_eq!(page.1[0]["subscription"], sub);
    assert_eq!(receipt(&c, "south", QEB).await.0, 404);
    assert_eq!(receipt(&c, "north", ABM).await.0, 409);
    assert_eq!(
        receipt(&c, "north", &QEB.replace(">NEU<", ">PV<")).await.0,
        422
    );
    assert_eq!(
        c.call(
            "POST",
            &format!("/subscriptions/{sub}/activation"),
            Some(json!({"on":"2027-03-01"}))
        )
        .await
        .0,
        409
    );
    assert_eq!(receipt(&c, "north", QEB).await.0, 200);
    let earlier_appointment = ABM.replace("<datum>2027-03-22", "<datum>2027-03-20");
    let confirmed = receipt(&c, "north", &earlier_appointment).await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed_for"], "2027-03-20");
    assert_eq!(receipt(&c, "north", ABM).await.0, 409);
    assert_eq!(receipt(&c, "north", ERLM).await.0, 409);
    c.set_today(date!(2027 - 03 - 22)).await;
    let (a, b) = tokio::join!(receipt(&c, "north", ERLM), receipt(&c, "north", ERLM));
    assert_eq!(a.0, 200, "{}", a.1);
    assert_eq!(a, b);
    assert_eq!(a.1["completed_on"], "2027-03-22");
    assert_eq!(receipt(&c, "north", QEB).await, a);
    assert_eq!(receipt(&c, "north", STORNO).await.0, 409);
    let cancel = STORNO.replace("SB-2027-0001", "SB-2027-0002");
    assert_eq!(receipt(&c, "north", &cancel).await.0, 200);
    assert_eq!(receipt(&c, "north", &cancel).await.0, 200);
    assert_eq!(
        c.call("GET", &format!("/subscriptions/{voided}"), None)
            .await
            .1["state"],
        "voided"
    );
    let facts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM facts WHERE kind='subscription-activated' AND actor='spri'",
    )
    .fetch_one(&c.contracts_owner)
    .await
    .unwrap();
    assert_eq!(facts, 1);
    c.drain().await;
    c.set_today(date!(2027 - 04 - 01)).await;
    let bills = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await
        .1;
    let first = bills
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["period"] == "2027-03-01")
        .expect("March");
    assert_eq!(first["gross"], "11.90", "{bills}");
    assert_eq!(
        c.call(
            "GET",
            &format!("/billing-accounts/{other_account}/bills"),
            None
        )
        .await
        .1,
        json!([])
    );
    let handed = format!("/bills/{}/handoff", first["id"].as_str().unwrap());
    let line = &c.call("GET", &handed, None).await.1["lines"][0];
    assert_eq!(line["from"], "2027-03-22", "{line}");
    c.finish().await;
}
