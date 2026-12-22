//! `POST /signups`: a sold contract in one call — idempotent on the seller's order,
//! every event naming it, a probe that starts nothing, a refusal that names the field.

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

fn order(reference: &str) -> Value {
    json!({
        "order_reference": reference,
        "concluded_on": "2026-11-20",
        "withdrawal_deadline": "2026-12-04",
        "evidence_digest": "sha256:9f2c",
        "customer": { "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
                      "city": "Musterstadt", "consumer": true, "salutation": "sie" },
        "account": { "invoice_email": "erika@example.org" },
        "contract": { "start": "2026-12-01", "initial_months": 24, "notice_months": 1, "renews": true,
                      "summary_before_conclusion": false, "approved_on": "2026-11-20" },
        "subscriptions": [{ "product": "Glasfaser 1000", "plan": "example-fibre@2026-11/glasfaser-1000" }]
    })
}

async fn of_type(c: &common::Ctx, kind: &str) -> Value {
    let filter = telco_service::testing::of_type(kind);
    c.call("GET", &format!("/events?{filter}"), None).await.1
}

async fn count(c: &common::Ctx, table: &str) -> i64 {
    let sql = match table {
        "customers" => "SELECT count(*) FROM customers",
        "billing_accounts" => "SELECT count(*) FROM billing_accounts",
        "subscriptions" => "SELECT count(*) FROM subscriptions",
        "contracts" => "SELECT count(*) FROM contracts",
        "events" => "SELECT count(*) FROM events",
        "signups" => "SELECT count(*) FROM signups",
        other => panic!("{other}"),
    };
    sqlx::query_scalar(sql).fetch_one(&c.owner).await.unwrap()
}

#[tokio::test]
async fn a_sold_contract_is_taken_once_and_every_event_names_the_order() {
    let c = ctx!(date!(2026 - 11 - 20));
    let (s, taken) = c
        .call("POST", "/signups", Some(order("SHOP-2026-0042")))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{taken}");
    assert_eq!(
        taken["contract"]["state"], "effective",
        "approved in the same call: {taken}"
    );
    assert_eq!(taken["contract"]["withdrawal_deadline"], "2026-12-04");
    assert_eq!(taken["contract"]["last_day_to_cancel"], "2028-10-31");
    assert!(
        taken["billing_account"]["number"]
            .as_str()
            .unwrap()
            .starts_with("KD-")
    );
    assert_eq!(
        taken["subscriptions"][0]["plan"],
        "example-fibre@2026-11/glasfaser-1000"
    );
    let contract = taken["contract"]["id"].as_str().unwrap().to_owned();
    let (_, kept) = c.call("GET", &format!("/contracts/{contract}"), None).await;
    assert_eq!(
        (
            kept["order_reference"].clone(),
            kept["evidence_digest"].clone()
        ),
        (json!("SHOP-2026-0042"), json!("sha256:9f2c"))
    );

    // Every event of the signup — the customer's included — carries the order.
    let (_, feed) = c.call("GET", "/events", None).await;
    let events = feed["events"].as_array().unwrap();
    assert!(events.len() >= 5, "{feed}");
    assert!(
        events.iter().all(|e| e["orderref"] == "SHOP-2026-0042"),
        "{feed}"
    );
    // A later event of the contract finds it through its subject.
    let sub = taken["subscriptions"][0]["id"].as_str().unwrap();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sub}/activation"),
            Some(json!({ "on": "2026-11-20" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let feed = of_type(&c, "de.telco.subscription.activated").await;
    assert_eq!(feed["events"][0]["orderref"], "SHOP-2026-0042", "{feed}");

    // The same order again: the first answer, nothing new.
    let (s, again) = c
        .call("POST", "/signups", Some(order("SHOP-2026-0042")))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(again, taken);
    assert_eq!(count(&c, "contracts").await, 1);
    // The same reference for another order is refused, naming the field.
    let mut other = order("SHOP-2026-0042");
    other["customer"]["name"] = json!("Max Mustermann");
    let (s, p) = c.call("POST", "/signups", Some(other)).await;
    assert_eq!(
        (s, p["code"].clone(), p["pointer"].clone()),
        (
            StatusCode::CONFLICT,
            json!("signup.conflict"),
            json!("/order_reference")
        ),
        "{p}"
    );
    assert!(
        !p.to_string().contains(&contract) && !p.to_string().contains("Erika"),
        "a conflict reveals nothing of the first sale: {p}"
    );
    // The stored row is a digest and the answer's ids: no name, no address.
    let (request, answer): (Vec<u8>, Value) = sqlx::query_as("SELECT request, answer FROM signups")
        .fetch_one(&c.owner)
        .await
        .unwrap();
    let stored = format!("{}{answer}", String::from_utf8_lossy(&request));
    assert!(stored.starts_with("sha256:"), "{stored}");
    for personal in [
        "Erika",
        "Mustermann",
        "Hauptstr",
        "Musterstadt",
        "erika@example.org",
    ] {
        assert!(!stored.contains(personal), "{personal} stored in signups");
    }
    // Customers made directly carry no order.
    c.signup().await;
    let feed = of_type(&c, "de.telco.customer.created").await;
    assert!(
        feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.get("orderref").is_none()),
        "{feed}"
    );
    c.finish().await;
}

#[tokio::test]
async fn a_probe_answers_in_full_and_starts_nothing() {
    let c = ctx!(date!(2026 - 11 - 20));
    let mut probe = order("PROBE-1");
    probe["probe"] = json!(true);
    let (s, taken) = c.call("POST", "/signups", Some(probe.clone())).await;
    assert_eq!(s, StatusCode::OK, "{taken}");
    assert_eq!(
        (taken["probe"].clone(), taken["contract"]["state"].clone()),
        (json!(true), json!("effective"))
    );
    for table in [
        "customers",
        "billing_accounts",
        "contracts",
        "subscriptions",
        "events",
        "signups",
    ] {
        assert_eq!(count(&c, table).await, 0, "{table}");
    }
    // Probing again is not a replay: nothing was kept.
    let (s, _) = c.call("POST", "/signups", Some(probe)).await;
    assert_eq!(s, StatusCode::OK);
    c.finish().await;
}

#[tokio::test]
async fn a_refusal_names_the_field_and_takes_nothing() {
    let c = ctx!(date!(2026 - 11 - 20));
    let mut malformed = order("SHOP-shape");
    malformed["subscriptions"][0]["term_months"] = json!("personal value");
    let (status, problem) = c.call("POST", "/signups", Some(malformed)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(problem["pointer"], "/subscriptions/0/term_months");
    assert!(!problem.to_string().contains("personal value"));
    let mut bad = order("SHOP-1");
    bad["account"] = json!({ "invoice_email": "keine Adresse" });
    let (s, p) = c.call("POST", "/signups", Some(bad)).await;
    assert_eq!(
        (s, p["code"].clone(), p["pointer"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("request.invalid"),
            json!("/account/invoice_email")
        ),
        "{p}"
    );
    let mut bad = order("SHOP-2");
    bad["subscriptions"][0]["plan"] = json!("erika@example.org");
    let (_, p) = c.call("POST", "/signups", Some(bad)).await;
    assert_eq!(
        (p["code"].clone(), p["pointer"].clone()),
        (json!("input.invalid"), json!("/subscriptions/0/plan")),
        "{p}"
    );
    assert!(!p.to_string().contains("erika@example.org"));
    let mut bad = order("SHOP-3");
    bad["contract"]["initial_months"] = json!(36);
    let (_, p) = c.call("POST", "/signups", Some(bad)).await;
    assert_eq!(
        (p["code"].clone(), p["pointer"].clone()),
        (json!("contract.term-too-long"), json!("/contract")),
        "{p}"
    );
    for reference in ["no spaces allowed", "erika@example.org"] {
        let (s, p) = c.call("POST", "/signups", Some(order(reference))).await;
        assert_eq!(
            (s, p["pointer"].clone()),
            (StatusCode::UNPROCESSABLE_ENTITY, json!("/order_reference")),
            "{p}"
        );
        assert!(
            !p.to_string().contains(reference),
            "the reference is not echoed: {p}"
        );
    }
    for table in [
        "customers",
        "billing_accounts",
        "contracts",
        "subscriptions",
        "events",
        "signups",
    ] {
        assert_eq!(
            count(&c, table).await,
            0,
            "{table}: a refused signup leaves nothing"
        );
    }
    c.finish().await;
}

#[tokio::test]
async fn concurrent_sales_of_the_same_order_create_one_contract() {
    let c = ctx!(date!(2026 - 11 - 20));
    let sale = || c.call("POST", "/signups", Some(order("SHOP-concurrent")));
    let ((first, a), (second, b)) = tokio::join!(sale(), sale());
    let mut statuses = [first, second];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CREATED]);
    assert_eq!(a, b);
    for table in [
        "customers",
        "billing_accounts",
        "contracts",
        "subscriptions",
        "signups",
    ] {
        assert_eq!(count(&c, table).await, 1, "{table}");
    }
    c.finish().await;
}

/// A business in Germany is never sent paper alone: an e-mail, PEPPOL or a Leitweg-ID.
#[tokio::test]
async fn a_business_account_needs_an_einvoice_route() {
    let c = ctx!(date!(2026 - 11 - 20));
    let mut business = order("SHOP-firm");
    business["customer"]["consumer"] = json!(false);
    business["account"] = json!({ "buyer_reference": "Bestellung 4711" });
    let (s, p) = c.call("POST", "/signups", Some(business.clone())).await;
    assert_eq!(
        (s, p["code"].clone(), p["pointer"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("account.einvoice-route-missing"),
            json!("/account/invoice_email")
        ),
        "{p}"
    );
    business["account"] = json!({ "buyer_reference": "991-12345-67" });
    let (s, taken) = c.call("POST", "/signups", Some(business)).await;
    assert_eq!(s, StatusCode::CREATED, "{taken}");
    let account = taken["billing_account"]["id"].as_str().unwrap();
    let (s, changed) = c
        .call(
            "POST",
            &format!("/billing-accounts/{account}/invoice-email"),
            Some(json!({ "invoice_email": "rechnung@firma.example" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        changed["invoice_email_since"], "2026-11-20",
        "the day of the address is the consent to e-mail"
    );
    let (s, p) = c
        .call(
            "POST",
            &format!("/billing-accounts/{account}/invoice-email"),
            Some(json!({ "invoice_email": null })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "the Leitweg-ID still routes it: {p}");
    assert_eq!(p["invoice_email_since"], Value::Null);
    let mut by_mail = order("SHOP-firm-mail");
    by_mail["customer"]["consumer"] = json!(false);
    by_mail["account"] = json!({ "invoice_email": "rechnung@firma.example" });
    let (_, taken) = c.call("POST", "/signups", Some(by_mail)).await;
    let account = taken["billing_account"]["id"].as_str().unwrap();
    let (s, p) = c
        .call(
            "POST",
            &format!("/billing-accounts/{account}/invoice-email"),
            Some(json!({ "invoice_email": null })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("account.einvoice-route-missing")
        ),
        "the e-mail was its only route: {p}"
    );
}
