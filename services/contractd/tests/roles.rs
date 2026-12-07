//! Role contracts of the contract lifecycle: a signup hand-over's states as `order@1`,
//! a contract's as `product-lifecycle@1`, each in the transaction of its fact, without
//! personal data, and listed by `/event-types`.

mod common;

use axum::http::StatusCode;
use contractd::roles;
use serde_json::{Value, json};
use telco_service::testing::CRM_TOKEN;
use time::macros::date;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

const PERSONAL: [&str; 5] = [
    "Erika",
    "Mustermann",
    "Hauptstr",
    "DE02120300000000202051",
    "erika@example.org",
];

/// A hand-over of two lines by the `crm` key; `approved` when the § 54 Abs. 3 approval
/// came with it.
fn body(order: &str, approved: bool) -> String {
    let mut contract = json!({ "start": "2026-12-01", "initial_months": 24, "notice_months": 1,
        "renews": true, "summary_before_conclusion": false });
    if approved {
        contract["approved_on"] = json!("2026-11-20");
    }
    json!({
        "order_reference": order,
        "concluded_on": "2026-11-20",
        "customer": { "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
                      "city": "Kleinwalde", "consumer": true, "salutation": "sie" },
        "account": { "invoice_email": "erika@example.org", "payment_method": "direct-debit",
                     "mandate_reference": "MANDAT-0001", "mandate_signed_on": "2026-11-20",
                     "iban": "DE02120300000000202051" },
        "contract": contract,
        "subscriptions": [
            { "product": "Glasfaser 1000", "plan": "example-fibre@2026-11/glasfaser-1000" },
            { "product": "TV", "plan": "example-fibre@2026-11/glasfaser-1000" }
        ]
    })
    .to_string()
}

async fn handover(c: &common::Ctx, order: &str, approved: bool) -> Value {
    let (s, v) = c
        .raw(
            "POST",
            "/signups",
            Some(body(order, approved)),
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v
}

async fn feed(c: &common::Ctx, kind: &str, subject: &str) -> Vec<Value> {
    let (s, feed) = c
        .call(
            "GET",
            &format!(
                "/events?{}&limit=500",
                telco_service::testing::filter(&format!(
                    r#"[{{"exact":{{"type":"{kind}","subject":"{subject}"}}}}]"#
                ))
            ),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{feed}");
    feed["events"].as_array().unwrap().clone()
}

fn states(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .map(|e| e["data"]["state"].as_str().unwrap())
        .collect()
}

/// Writes the role documents to `TELCO_ROLE_DOCUMENTS` when set, for `check.py`.
fn keep(name: &str, events: &[Value]) {
    if let Ok(dir) = std::env::var("TELCO_ROLE_DOCUMENTS") {
        std::fs::create_dir_all(&dir).unwrap();
        for (i, e) in events.iter().enumerate() {
            std::fs::write(format!("{dir}/{name}-{i}.json"), e["data"].to_string()).unwrap();
        }
    }
}

fn free_of_personal_data(events: &[Value]) {
    let text = Value::Array(events.to_vec()).to_string();
    for p in PERSONAL {
        assert!(!text.contains(p), "{p} in a role event: {text}");
    }
}

async fn activate(c: &common::Ctx, subscription: &Value) {
    let id = subscription["id"].as_str().unwrap();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{id}/activation"),
            Some(json!({ "on": "2026-12-01" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn a_handover_reports_its_order_from_acknowledged_to_completed() {
    let c = ctx!(date!(2026 - 11 - 20));
    let taken = handover(&c, "ORD-2026-000417", false).await;
    let contract = taken["contract"]["id"].as_str().unwrap();
    // order@1: the subject is the client reference, and so is the partition key (telco
    // keeps no order id apart from it).
    let subject = "ORD-2026-000417";
    assert_eq!(
        states(&feed(&c, roles::ORDER_CHANGED, subject).await),
        ["acknowledged"]
    );

    // A replay of the hand-over reports nothing new.
    let (s, _) = c
        .raw(
            "POST",
            "/signups",
            Some(body("ORD-2026-000417", false)),
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(feed(&c, roles::ORDER_CHANGED, subject).await.len(), 1);
    let (s, _) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({ "approved_on": "2026-11-22" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let subs = taken["subscriptions"].as_array().unwrap();
    activate(&c, &subs[0]).await;
    activate(&c, &subs[1]).await;
    let events = feed(&c, roles::ORDER_CHANGED, subject).await;
    assert_eq!(
        states(&events),
        ["acknowledged", "inProgress", "inProgress", "completed"]
    );
    for e in &events {
        assert_eq!(
            (
                &e["dataschema"],
                &e["subject"],
                &e["partitionkey"],
                &e["orderref"]
            ),
            (
                &json!(roles::ORDER),
                &json!(subject),
                &json!(subject),
                &json!("ORD-2026-000417")
            )
        );
        assert_eq!(e["data"]["profile"], "order@1");
        assert_eq!(e["data"]["client_reference"], "ORD-2026-000417");
        assert_eq!(e["dataclassification"], "confidential");
    }
    // Items follow the hand-over's lines; each names the contract as its product.
    let items: Vec<(&str, &str)> = events[2]["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["id"].as_str().unwrap(), i["state"].as_str().unwrap()))
        .collect();
    assert_eq!(items, [("1", "completed"), ("2", "inProgress")]);
    let done = &events[3]["data"]["items"][1];
    assert_eq!(done["product"]["id"], contract);
    assert_eq!(
        done["effective"],
        json!({ "date": "2026-12-01", "zone": "Europe/Berlin" })
    );
    assert_eq!(
        events[3]["data"]["extensions"]["de.telco"]["subscriptions"],
        json!([subs[0]["id"], subs[1]["id"]])
    );
    free_of_personal_data(&events);
    keep("order", &events);

    // Approved with the hand-over, the work starts at once; voided, the order is cancelled.
    handover(&c, "ORD-2026-000418", true).await;
    assert_eq!(
        states(&feed(&c, roles::ORDER_CHANGED, "ORD-2026-000418").await),
        ["acknowledged", "inProgress"]
    );
    let other = handover(&c, "ORD-2026-000419", false).await;
    let other = other["contract"]["id"].as_str().unwrap();
    let (s, _) = c
        .call("POST", &format!("/contracts/{other}/void"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let cancelled = feed(&c, roles::ORDER_CHANGED, "ORD-2026-000419").await;
    assert_eq!(states(&cancelled), ["acknowledged", "cancelled"]);
    assert_eq!(cancelled[1]["data"]["reason"]["code"], "other");
    keep("order-cancelled", &cancelled);
    c.finish().await;
}

#[tokio::test]
async fn a_contract_reports_its_product_from_created_to_terminated() {
    let c = ctx!(date!(2026 - 11 - 20));
    let taken = handover(&c, "ORD-2026-000500", true).await;
    let contract = taken["contract"]["id"].as_str().unwrap().to_owned();
    let account = taken["billing_account"]["id"].as_str().unwrap().to_owned();
    // product-lifecycle@1: the subject and the partition key are the product.id.
    let subject = contract.clone();
    let subs = taken["subscriptions"].as_array().unwrap();
    activate(&c, &subs[0]).await;
    activate(&c, &subs[1]).await;
    c.set_today(date!(2026 - 12 - 10)).await;
    let (s, t) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2026-12-10" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let end = t["effective"].as_str().unwrap().to_owned();
    let after: time::Date = telco_core::period::parse_date(&end)
        .unwrap()
        .next_day()
        .unwrap();
    contractd::passes::endings(&c.pool, after).await.unwrap();

    let events = feed(&c, roles::PRODUCT_CHANGED, &subject).await;
    assert_eq!(
        states(&events),
        ["created", "active", "pendingTerminate", "terminated"]
    );
    let previous: Vec<&Value> = events
        .iter()
        .map(|e| &e["data"]["previous_state"])
        .collect();
    assert_eq!(
        previous,
        [
            &Value::Null,
            &json!("created"),
            &json!("active"),
            &json!("pendingTerminate")
        ]
    );
    for e in &events {
        assert_eq!(
            (
                &e["dataschema"],
                &e["subject"],
                &e["partitionkey"],
                &e["orderref"]
            ),
            (
                &json!(roles::PRODUCT_LIFECYCLE),
                &json!(subject),
                &json!(subject),
                &json!("ORD-2026-000500")
            )
        );
        let d = &e["data"];
        assert_eq!(
            (
                &d["product"]["id"],
                &d["product"]["account"],
                &d["sector"],
                &d["client_reference"]
            ),
            (
                &json!(contract),
                &json!(account),
                &json!("telco"),
                &json!("ORD-2026-000500")
            )
        );
        assert_eq!(d["contract"], format!("telco:contract/{contract}"));
    }
    assert_eq!(events[1]["data"]["effective"]["date"], "2026-12-01");
    assert_eq!(
        events[2]["data"]["reason"]["code"],
        "terminated-by-customer"
    );
    assert_eq!(events[2]["data"]["effective"]["date"], end.as_str());
    assert_eq!(events[3]["data"]["effective"]["date"], end.as_str());
    free_of_personal_data(&events);
    keep("product", &events);

    // A contract made outside a hand-over, voided before its approval.
    let (_, _, other) = c.signup().await;
    let (s, _) = c
        .call("POST", &format!("/contracts/{other}/void"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let voided = feed(&c, roles::PRODUCT_CHANGED, &other).await;
    assert_eq!(states(&voided), ["created", "cancelled"]);
    assert!(voided[1]["data"].get("client_reference").is_none());
    assert!(voided[1].get("orderref").is_none());
    assert_eq!(
        voided[1]["data"]["extensions"]["de.telco"]["rule"],
        "DE-TKG-54-3-approval"
    );
    keep("product-cancelled", &voided);
    c.finish().await;
}

#[tokio::test]
async fn the_catalogue_lists_the_role_contracts() {
    let c = ctx!(date!(2026 - 11 - 20));
    let (s, types) = c.call("GET", "/event-types", None).await;
    assert_eq!(s, StatusCode::OK);
    let emits = types["emits"].as_array().unwrap();
    for r in roles::EMITTED {
        let listed = emits
            .iter()
            .find(|e| e["type"] == r.name)
            .unwrap_or_else(|| panic!("{} is not listed", r.name));
        assert_eq!(
            (&listed["dataschema"], &listed["source"]),
            (&json!(r.dataschema), &json!("urn:telco:contractd"))
        );
    }
    c.finish().await;
}
