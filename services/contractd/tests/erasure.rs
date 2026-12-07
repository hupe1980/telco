//! Erasure: the operator's command clears every place a customer's personal data lives
//! and emits one `erasure@1`; another role's `erasure@1` at the inbox is answered with a
//! confirmation, `pending` while a contract runs and final when it ends.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::testing::CRM_TOKEN;
use telco_service::webhook::{self, Secret};
use time::macros::date;
use tower::ServiceExt;
use uuid::Uuid;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

const NAME: &str = "Erika Mustermann";
const STREET: &str = "Hauptstr. 1";
const IBAN: &str = "DE02120300000000202051";
const EMAIL: &str = "erika@example.org";

/// A sold contract, handed over by the `crm` key: direct debit, invoice address.
async fn handover(c: &common::Ctx, order: &str) -> Value {
    let body = json!({
        "order_reference": order,
        "concluded_on": "2026-11-20",
        "customer": { "name": NAME, "street": STREET, "postcode": "12345",
                      "city": "Kleinwalde", "consumer": true, "salutation": "sie" },
        "account": { "invoice_email": EMAIL, "payment_method": "direct-debit",
                     "mandate_reference": "MANDAT-0001", "mandate_signed_on": "2026-11-20", "iban": IBAN },
        "contract": { "start": "2026-12-01", "initial_months": 24, "notice_months": 1, "renews": true,
                      "summary_before_conclusion": false, "approved_on": "2026-11-20" },
        "subscriptions": [{ "product": "Glasfaser 1000", "plan": "example-fibre@2026-11/glasfaser-1000" }]
    });
    let (s, v) = c
        .raw("POST", "/signups", Some(body.to_string()), Some(CRM_TOKEN))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v
}

async fn form(c: &common::Ctx, method: &str, path: &str, data: String) -> (StatusCode, String) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(data))
        .unwrap();
    let res = c.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.into()).unwrap())
}

/// The customer cancels online; the operator accepts it for `contract`.
async fn cancel(c: &common::Ctx, contract: &str) {
    let (_, page) = form(c, "GET", "/kuendigen", String::new()).await;
    let id = page
        .split("name=\"id\" value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    let body = format!(
        "id={id}&name=Erika+Mustermann&email=erika%40example.org&contract=Vertrag+von+Erika+Mustermann&kind=ordinary&requested_on=&reason=Umzug%0Ains+Ausland"
    );
    let (s, receipt) = form(c, "POST", "/kuendigen", body).await;
    assert_eq!(s, StatusCode::OK, "{receipt}");
    let cmd = json!({"accepted": true, "contract": contract, "verification": "Identität geprüft."});
    let (s, v) = c
        .call(
            "POST",
            &format!("/selfcare/cancellations/{id}/decision"),
            Some(cmd),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

/// A failed visit on the line, with the field system's free text.
async fn visit(c: &common::Ctx, subscription: &str) {
    let case = Uuid::now_v7();
    let (s, v) = c
        .call(
            "POST",
            "/appointment-cases",
            Some(
                json!({"id": case, "subscription": subscription, "monthly_fee": "60.00",
                        "tariff_reference": "Angebot 42", "sender": null}),
            ),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let data = json!({"profile": "appointment@1", "client_reference": case, "status": "failed",
        "on": {"date": "2026-12-01", "zone": "Europe/Berlin"}, "responsible": "customer",
        "performer": "Elektro Muster GmbH", "reason": "Frau Mustermann nicht angetroffen."});
    let event = json!({"specversion": "1.0", "id": "visit-1/failed", "source": "urn:visit-source",
        "type": "de.fieldlink.visit.failed", "subject": case,
        "dataschema": "urn:open-utility-stack:appointment:1", "data": data});
    let (s, v) = c
        .call(
            "POST",
            &format!("/appointment-cases/{case}/evidence"),
            Some(event),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

/// Ends every contract whose termination took effect before `day`.
async fn end_contracts(c: &common::Ctx, day: time::Date) {
    c.set_today(day).await;
    contractd::passes::endings(&c.pool, day).await.unwrap();
}

/// Every row of every table of contractd's schema, as text.
async fn everything(c: &common::Ctx) -> String {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'contractd' AND table_type = 'BASE TABLE' ORDER BY 1",
    )
    .fetch_all(&c.owner)
    .await
    .unwrap();
    let mut all = String::new();
    for t in tables {
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT t::text FROM contractd.{t} t"
        )))
        .fetch_all(&c.owner)
        .await
        .unwrap();
        for r in rows {
            all.push_str(&t);
            all.push_str(": ");
            all.push_str(&r);
            all.push('\n');
        }
    }
    all
}

async fn role_events(c: &common::Ctx, kind: &str) -> Vec<Value> {
    let (_, feed) = c
        .call(
            "GET",
            &format!(
                "/events?{}&limit=500",
                telco_service::testing::of_type(kind)
            ),
            None,
        )
        .await;
    feed["events"].as_array().unwrap().clone()
}

/// A signed `POST /inbox` carrying `data` as an `erasure@1`.
async fn deliver(c: &common::Ctx, id: &str, data: &Value, secret: &str) -> (StatusCode, Value) {
    // The stack's erasure@1 envelope: the client reference when set, never the person,
    // and no partition key.
    let mut event = json!({
        "specversion": "1.0", "id": id, "source": "https://esales.example/tenant-1",
        "type": "de.esales.person.erased", "time": "2026-12-04T09:00:00Z",
        "datacontenttype": "application/json", "dataschema": "urn:open-utility-stack:erasure:1",
        "dataclassification": "confidential", "dataregulation": "GDPR",
        "datacategory": "standard", "correlationid": "c-1", "data": data
    });
    if let Some(reference) = data.get("client_reference") {
        event["subject"] = reference.clone();
    }
    let body = event.to_string();
    let ts = webhook::now_unix();
    let sig = webhook::sign(&Secret::parse(secret).unwrap(), id, ts, body.as_bytes());
    let req = Request::builder()
        .method("POST")
        .uri("/inbox")
        .header(header::CONTENT_TYPE, "application/cloudevents+json")
        .header(webhook::ID, id)
        .header(webhook::TIMESTAMP, ts.to_string())
        .header(webhook::SIGNATURE, sig)
        .body(Body::from(body))
        .unwrap();
    let res = c.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn request(order: &str) -> Value {
    json!({
        "profile": "erasure@1", "client_reference": "dsar-2026-11-0173",
        "subject": { "kind": "party", "id": "p-1", "scheme": "esales" },
        "also_known_as": [{ "kind": "other", "id": order, "scheme": "esales" }],
        "basis": "request", "erased_at": "2026-12-04T09:00:00Z",
        "a_member_added_later": { "kept": false }
    })
}

/// Writes the role documents to `TELCO_ROLE_DOCUMENTS` when set, for `check.py`.
fn keep(name: &str, doc: &Value) {
    if let Ok(dir) = std::env::var("TELCO_ROLE_DOCUMENTS") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!("{dir}/{name}.json"), doc.to_string()).unwrap();
    }
}

/// While a contract runs, the Desk is refused; only operators erase; bodies are strict.
async fn refused_while_running(c: &common::Ctx, path: &str, cmd: &Value) {
    let (s, p) = c.call("POST", path, Some(cmd.clone())).await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::CONFLICT, json!("erasure.contract-active")),
        "{p}"
    );
    let (s, p) = c
        .raw("POST", path, Some(cmd.to_string()), Some(CRM_TOKEN))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "operators only: {p}");
    let (s, p) = c
        .call(
            "POST",
            path,
            Some(json!({"reference": "x", "basis": "whim"})),
        )
        .await;
    assert_eq!(
        (s, p["pointer"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("/basis"))
    );
    let (s, _) = c
        .call(
            "POST",
            path,
            Some(json!({"reference": "x", "basis": "request", "name": NAME})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

/// Nothing of the person is left in any table; ids, dates and terms are.
async fn nothing_is_left(c: &common::Ctx, customer: &str, account: &str, contract: &str) {
    let all = everything(c).await;
    for gone in [
        "Mustermann",
        STREET,
        "Kleinwalde",
        IBAN,
        EMAIL,
        "MANDAT-0001",
        "Elektro Muster",
        "Ausland",
    ] {
        assert!(
            !all.contains(gone),
            "{gone} is still held:\n{}",
            all.lines()
                .filter(|l| l.contains(gone))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let (_, read) = c.call("GET", &format!("/customers/{customer}"), None).await;
    assert_eq!(
        (
            read["name"].clone(),
            read["street"].clone(),
            read["erased_on"].clone()
        ),
        (Value::Null, Value::Null, json!("2028-12-01"))
    );
    let (_, paying) = c
        .call("GET", &format!("/billing-accounts/{account}"), None)
        .await;
    assert_eq!(
        (paying["iban"].clone(), paying["payment_method"].clone()),
        (Value::Null, json!("transfer"))
    );
    let (_, ended) = c.call("GET", &format!("/contracts/{contract}"), None).await;
    assert_eq!(ended["state"], "ended");
    let receipt: String = sqlx::query_scalar("SELECT receipt FROM cancellation_declarations")
        .fetch_one(&c.owner)
        .await
        .unwrap();
    assert!(
        receipt.contains("Name: [gelöscht]") && receipt.contains("Bestätigungsadresse: [gelöscht]"),
        "{receipt}"
    );
}

/// The one erasure@1: it names the customer by references only.
fn named_by_references(event: &Value, ids: &[&str; 3], erased: &Value) {
    let [customer, account, contract] = *ids;
    assert_eq!(event["dataschema"], "urn:open-utility-stack:erasure:1");
    // The request's reference, never the person; no partition key.
    assert_eq!(event["subject"], "DSAR-2028-0001");
    assert!(event.get("partitionkey").is_none(), "{event}");
    assert_eq!(event["dataclassification"], "confidential");
    let data = &event["data"];
    assert_eq!(
        data["subject"],
        json!({"kind": "party", "id": customer, "scheme": "telco"})
    );
    assert_eq!(data["client_reference"], "DSAR-2028-0001");
    assert_eq!(data["basis"], "request");
    assert_eq!(data["retained"], erased["retained"]);
    assert!(data["erased_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        data["also_known_as"],
        json!([
            {"kind": "account", "id": account, "scheme": "telco"},
            {"kind": "contract", "id": contract, "scheme": "telco"},
            {"kind": "other", "id": "SHOP-2026-0042", "scheme": "crm"}
        ])
    );
    assert!(!data.to_string().contains("Muster"));
    keep("erasure", data);
}

#[tokio::test]
async fn the_operator_erases_a_former_customer_everywhere_once() {
    let c = ctx!(date!(2026 - 12 - 01));
    let taken = handover(&c, "SHOP-2026-0042").await;
    let customer = taken["customer"]["id"].as_str().unwrap().to_owned();
    let account = taken["billing_account"]["id"].as_str().unwrap().to_owned();
    let contract = taken["contract"]["id"].as_str().unwrap().to_owned();
    let line = taken["subscriptions"][0]["id"].as_str().unwrap().to_owned();
    visit(&c, &line).await;
    cancel(&c, &contract).await;
    assert!(everything(&c).await.contains("Mustermann"));

    let path = format!("/customers/{customer}/erasure");
    let cmd = json!({"reference": "DSAR-2028-0001", "basis": "request"});
    refused_while_running(&c, &path, &cmd).await;

    end_contracts(&c, date!(2028 - 12 - 01)).await;
    let events_before = role_events(&c, "de.telco.customer.erased").await;
    assert!(events_before.is_empty());
    let (s, erased) = c.call("POST", &path, Some(cmd.clone())).await;
    assert_eq!(s, StatusCode::CREATED, "{erased}");
    assert_eq!(erased["actor"], "operator");
    assert_eq!(erased["erased_on"], "2028-12-01");
    assert_eq!(
        erased["retained"],
        json!([
            {"category": "invoices", "basis": "Art. 17(3)(b) GDPR with § 14b UStG, § 147 AO", "until": "2036-12-31"},
            {"category": "ledger", "basis": "Art. 17(3)(b) GDPR with § 147 AO, § 257 HGB", "until": "2038-12-31"}
        ])
    );

    nothing_is_left(&c, &customer, &account, &contract).await;

    let events = role_events(&c, "de.telco.customer.erased").await;
    assert_eq!(events.len(), 1);
    named_by_references(&events[0], &[&customer, &account, &contract], &erased);

    // Again: the first record, no second event; the record cannot be changed.
    let (s, again) = c
        .call(
            "POST",
            &path,
            Some(json!({"reference": "other", "basis": "other"})),
        )
        .await;
    assert_eq!((s, &again), (StatusCode::OK, &erased));
    assert_eq!(role_events(&c, "de.telco.customer.erased").await.len(), 1);
    let refused = sqlx::query("UPDATE erasures SET basis = 'other'")
        .execute(&c.pool)
        .await;
    assert!(refused.is_err());
    // The append-only evidence still refuses any other change.
    let refused = sqlx::query("UPDATE appointment_evidence SET kind = 'done'")
        .execute(&c.pool)
        .await;
    assert!(refused.is_err());
    c.finish().await;
}

#[tokio::test]
async fn another_roles_erasure_is_answered_pending_then_final() {
    let c = ctx!(date!(2026 - 12 - 01));
    let taken = handover(&c, "SHOP-2026-0042").await;
    let customer = taken["customer"]["id"].as_str().unwrap().to_owned();
    let contract = taken["contract"]["id"].as_str().unwrap().to_owned();

    // The contract runs: pending until the day after it ends.
    let (s, v) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({"received_on": "2026-12-01"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = deliver(
        &c,
        "esales-erasure-1",
        &request("SHOP-2026-0042"),
        common::CRM_INBOX_SECRET,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!({"outcome": "applied", "erasure": "pending"}));
    // A redelivery changes nothing.
    let (s, v) = deliver(
        &c,
        "esales-erasure-1",
        &request("SHOP-2026-0042"),
        common::CRM_INBOX_SECRET,
    )
    .await;
    assert_eq!((s, v), (StatusCode::OK, json!({"outcome": "duplicate"})));
    let answers = role_events(&c, "de.telco.erasure.confirmed").await;
    assert_eq!(answers.len(), 1);
    let pending = &answers[0]["data"];
    assert_eq!(
        answers[0]["dataschema"],
        "urn:open-utility-stack:erasure:1:confirmation"
    );
    // The confirmation's subject is the erasure answered; no partition key.
    assert_eq!(answers[0]["subject"], "esales-erasure-1");
    assert!(answers[0].get("partitionkey").is_none());
    // The answer continues the sender's chain, caused by its event, the sender acting.
    assert_eq!(
        (
            &answers[0]["correlationid"],
            &answers[0]["causationid"],
            &answers[0]["authtype"],
            &answers[0]["authid"]
        ),
        (
            &json!("c-1"),
            &json!("esales-erasure-1"),
            &json!("service_account"),
            &json!("crm")
        )
    );
    assert_eq!(pending["outcome"], "pending");
    assert_eq!(pending["expected_by"], "2028-12-01");
    assert_eq!(pending["erasure"], "esales-erasure-1");
    assert_eq!(
        pending["subject"],
        json!({"kind": "party", "id": "p-1", "scheme": "esales"})
    );
    assert_eq!(pending["consumer"], "telco");
    keep("confirmation-pending", pending);
    let (_, read) = c.call("GET", &format!("/customers/{customer}"), None).await;
    assert_eq!(read["name"], NAME);

    // The contract ends: the customer is erased and the final answer follows.
    end_contracts(&c, date!(2028 - 12 - 01)).await;
    let (_, read) = c.call("GET", &format!("/customers/{customer}"), None).await;
    assert_eq!(
        (read["name"].clone(), read["erased_on"].clone()),
        (Value::Null, json!("2028-12-01"))
    );
    let answers = role_events(&c, "de.telco.erasure.confirmed").await;
    assert_eq!(answers.len(), 2);
    let last = &answers[1]["data"];
    assert_eq!(last["outcome"], "retained");
    assert_eq!(last["erasure"], "esales-erasure-1");
    assert_eq!(last["retained"][0]["until"], "2036-12-31");
    assert!(last.get("expected_by").is_none());
    keep("confirmation-retained", last);
    let erased = role_events(&c, "de.telco.customer.erased").await;
    assert_eq!(erased.len(), 1);
    assert_eq!(erased[0]["data"]["client_reference"], "dsar-2026-11-0173");
    assert_eq!(erased[0]["subject"], "dsar-2026-11-0173");
    assert!(erased[0].get("partitionkey").is_none());
    assert_eq!(answers[1]["subject"], "esales-erasure-1");
    let actor: String = sqlx::query_scalar("SELECT actor FROM erasures")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(actor, "inbox:crm");
    // Another pass completes nothing twice.
    contractd::passes::endings(&c.pool, date!(2028 - 12 - 02))
        .await
        .unwrap();
    assert_eq!(role_events(&c, "de.telco.erasure.confirmed").await.len(), 2);
    c.finish().await;
}

#[tokio::test]
async fn an_erasure_for_an_ended_contract_is_done_at_once_and_strangers_are_none_held() {
    let c = ctx!(date!(2026 - 12 - 01));
    handover(&c, "SHOP-2026-0042").await;
    let taken = handover(&c, "SHOP-2026-0043").await;
    let contract = taken["contract"]["id"].as_str().unwrap().to_owned();
    c.call(
        "POST",
        &format!("/contracts/{contract}/termination"),
        Some(json!({"received_on": "2026-12-01"})),
    )
    .await;
    end_contracts(&c, date!(2028 - 12 - 01)).await;

    // fieldlink did not hand the order over: telco holds nothing for it to erase.
    let (s, v) = deliver(
        &c,
        "f-1",
        &request("SHOP-2026-0043"),
        common::FIELDLINK_INBOX_SECRET,
    )
    .await;
    assert_eq!(
        (s, v),
        (
            StatusCode::OK,
            json!({"outcome": "applied", "erasure": "none-held"})
        )
    );
    // Nor does crm know a reference telco never saw.
    let (s, v) = deliver(
        &c,
        "e-0",
        &request("SHOP-1999-0001"),
        common::CRM_INBOX_SECRET,
    )
    .await;
    assert_eq!(
        (s, v),
        (
            StatusCode::OK,
            json!({"outcome": "applied", "erasure": "none-held"})
        )
    );
    let none = role_events(&c, "de.telco.erasure.confirmed").await;
    assert_eq!(none[0]["data"]["outcome"], "none-held");
    keep("confirmation-none-held", &none[0]["data"]);
    assert!(role_events(&c, "de.telco.customer.erased").await.is_empty());

    // crm did: erased now, one erasure@1, the answer says what stays. Its request names
    // no client_reference, and telco makes none up: no reference, no subject.
    let mut unnamed = request("SHOP-2026-0043");
    unnamed.as_object_mut().unwrap().remove("client_reference");
    let (s, v) = deliver(&c, "e-1", &unnamed, common::CRM_INBOX_SECRET).await;
    assert_eq!(
        (s, v),
        (
            StatusCode::OK,
            json!({"outcome": "applied", "erasure": "retained"})
        )
    );
    let erased = role_events(&c, "de.telco.customer.erased").await;
    assert_eq!(erased.len(), 1);
    assert!(erased[0]["data"].get("client_reference").is_none());
    assert!(erased[0].get("subject").is_none());
    assert!(erased[0].get("partitionkey").is_none());
    // The same source and id from another sender is a conflict; nothing is applied.
    let (s, v) = deliver(
        &c,
        "e-1",
        &request("SHOP-2026-0043"),
        common::FIELDLINK_INBOX_SECRET,
    )
    .await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::CONFLICT, json!("inbox.conflict"))
    );
    // An unknown secret is refused and changes nothing.
    let stranger = "whsec_c3RyYW5nZXItc2VjcmV0LTAxMjM0NTY3ODkwMTIz";
    let (s, v) = deliver(&c, "e-2", &request("SHOP-2026-0042"), stranger).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNAUTHORIZED, json!("inbox.unauthenticated"))
    );
    assert_eq!(role_events(&c, "de.telco.erasure.confirmed").await.len(), 3);
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM customers WHERE name IS NOT NULL")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(held, 1, "only the erased customer lost its name");
    c.finish().await;
}
