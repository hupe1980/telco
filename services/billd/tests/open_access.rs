//! A carrier receipt reaches the sealed wholesale bill through the real service boundary.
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
        .expect("March invoice");
    assert_eq!(first["content"]["document"]["service_from"], "2027-03-22");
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
    reconcile_with_partner_client(&c, &account, &other_account, first).await;
    c.finish().await;
}

async fn reconcile_with_partner_client(c: &Ctx, account: &str, other: &str, sealed: &Value) {
    use rutmf::api::{Auth, Query, ReqwestTransport, tmf678::CustomerBillClient};
    use telco_service::auth::{Key, Keys, Role};
    // Deploy the same router with two independently configured partner principals.
    let keys = [(account, "first"), (other, "second")].map(|(id, name)| Key {
        name: name.into(),
        role: Role::parse(&format!("bill-reader:{id}")).unwrap(),
        secret: format!("{name}-partner-test-key"),
        scope: telco_service::filter::Scope::ALL,
    });
    let app = billd::router(
        c.billd_state.clone(),
        Keys(std::sync::Arc::new(keys.into())),
        None,
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let client = |name| {
        CustomerBillClient::from_host(
            &host,
            ReqwestTransport::builder()
                .auth(Auth::Bearer(format!("{name}-partner-test-key")))
                .build()
                .unwrap(),
        )
        .unwrap()
    };
    let id = sealed["id"].as_str().unwrap();
    let q = Query::new();
    let first = client("first");
    let bill = first.get_customer_bill(id, &q).await.unwrap();
    assert_eq!(bill.bill_no.as_deref(), sealed["number"].as_str());
    assert_eq!(bill.billing_account.unwrap().id, account);
    assert_eq!(
        bill.tax_included_amount.unwrap().value.unwrap(),
        "11.90".parse::<rust_decimal::Decimal>().unwrap()
    );
    assert_eq!(
        bill.tax_excluded_amount.unwrap().value.unwrap(),
        rust_decimal::Decimal::TEN
    );
    let period = bill.billing_period.unwrap();
    assert_eq!(
        period.start_date_time.unwrap().to_string(),
        "2027-03-22T00:00:00+01:00"
    );
    assert_eq!(
        period.end_date_time.unwrap().to_string(),
        "2027-03-31T23:59:59.999999999+02:00"
    );
    let page = first
        .list_customer_bills(&Query::new().limit(1))
        .await
        .unwrap();
    assert!(page.partial);
    assert_eq!(page.result_count, Some(1));
    let next = first
        .list_customer_bills(&Query::new().limit(1).offset(1))
        .await
        .unwrap();
    assert_ne!(page.items[0].id, next.items[0].id);
    assert!(!next.partial);
    assert!(
        client("second")
            .list_customer_bills(&Query::new().filter("billingAccount.id", account))
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_scoped_problem(&client("second"), id).await;
    assert_partner_access_boundaries(&host, id).await;
    let (status, credit) = c
        .call(
            "POST",
            &format!("/bills/{id}/credit-note"),
            Some(json!({"reason":"Vertragskorrektur"})),
        )
        .await;
    assert_eq!(status, 201, "{credit}");
    let note = first
        .get_customer_bill(credit["id"].as_str().unwrap(), &q)
        .await
        .unwrap();
    assert_eq!(note.category.as_deref(), Some("credit-note"));
    assert_eq!(
        note.tax_included_amount.unwrap().value.unwrap(),
        "-11.90".parse::<rust_decimal::Decimal>().unwrap()
    );
    server.abort();
}

async fn assert_scoped_problem(client: &rutmf::api::tmf678::CustomerBillClient, id: &str) {
    let error = client
        .get_customer_bill(id, &rutmf::api::Query::new())
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(reqwest::StatusCode::NOT_FOUND));
    let problem = error.problem().unwrap();
    assert_eq!(problem.status, error.status());
    assert_eq!(problem.extensions["code"], "not-found");
    assert_eq!(
        problem.detail.as_deref(),
        Some("Unter dieser ID wurde keine Rechnung gefunden.")
    );
}

async fn assert_partner_access_boundaries(host: &str, id: &str) {
    let http = reqwest::Client::new();
    let path = "/tmf-api/customerBillManagement/v5/customerBill";
    let foreign = http
        .get(format!("{host}{path}/{id}"))
        .bearer_auth("second-partner-test-key")
        .send()
        .await
        .unwrap();
    let missing = http
        .get(format!("{host}{path}/{}", uuid::Uuid::nil()))
        .bearer_auth("second-partner-test-key")
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), 404);
    assert_eq!(missing.status(), 404);
    assert_eq!(foreign.text().await.unwrap(), missing.text().await.unwrap());
    assert_eq!(
        http.get(format!("{host}/bills/{id}"))
            .bearer_auth("first-partner-test-key")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
}
