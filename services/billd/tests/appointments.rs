//! One missed visit across the evidence, decision and financial boundaries.
mod common;

use common::{Ctx, TOKEN};
use serde_json::{Value, json};
use telco_service::testing::{BI_TOKEN, CRM_TOKEN};
use time::macros::date;
use uuid::Uuid;

async fn create(c: &Ctx, sender: &str) -> (String, Uuid, Uuid) {
    let (_, account, contract) = c.signup().await;
    let (status, body) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({"approved_on":"2026-10-01"})),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let (status, sub) = c.call("POST", &format!("/contracts/{contract}/subscriptions"),
        Some(json!({"product":"Internet","plan":"glasfaser-1000","book_version":"example-fibre@2026-11"}))).await;
    assert!(status.is_success(), "{sub}");
    let subscription = sub["id"].as_str().unwrap().parse::<Uuid>().unwrap();
    let case_id = Uuid::now_v7();
    let (status, case) = c.call("POST","/appointment-cases",Some(json!({
        "id":case_id,"subscription":subscription,"sender":sender,"monthly_fee":"60.00","tariff_reference":"Vertragsbestätigung V-601"
    }))).await;
    assert!(status.is_success(), "{case}");
    (account, case_id, subscription)
}

/// An `appointment@1` report about `case`, as fieldlink sends it.
fn report(case: Uuid, status: &str, facts: &Value) -> Value {
    let mut data = json!({"profile":"appointment@1","client_reference":case,"status":status});
    for (k, v) in facts.as_object().unwrap() {
        data[k] = if k == "on" {
            json!({"date":v,"zone":"Europe/Berlin"})
        } else {
            v.clone()
        };
    }
    json!({"specversion":"1.0","id":format!("{case}-{status}"),"source":"urn:fieldlink:test",
        "subject":case,"type":format!("de.fieldlink.visit.{status}"),
        "dataschema":"urn:open-utility-stack:appointment:1","data":data})
}

async fn submit(c: &Ctx, path: &str, message: &Value, key: &str) -> (u16, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}{path}", c.contractd_url))
        .bearer_auth(key)
        .json(message)
        .send()
        .await
        .unwrap();
    (response.status().as_u16(), response.json().await.unwrap())
}

async fn retry_after_acknowledgement_failure(c: &Ctx) {
    // Lose the acknowledgement after the award was queued.
    sqlx::query("REVOKE INSERT ON billd.inbox FROM billd_app")
        .execute(&c.owner)
        .await
        .unwrap();
    assert!(!c.drain().await.behind.is_empty());
    sqlx::query("GRANT INSERT ON billd.inbox TO billd_app")
        .execute(&c.owner)
        .await
        .unwrap();
    let deliveries = c.drain().await;
    assert!(deliveries.behind.is_empty(), "{:?}", deliveries.behind);
}

#[tokio::test]
async fn disputed_visit_credits_one_account_once_after_review() {
    let Some(c) = common::ctx(date!(2026 - 11 - 23)).await else {
        return;
    };
    let (account, id, subscription) = create(&c, "field-east").await;
    let base = format!("/appointment-cases/{id}");
    let evidence = format!("{base}/evidence");
    let agree = report(
        id,
        "confirmed",
        &json!({"on":"2026-11-20","from":"08:00","until":"12:00"}),
    );
    let fail = report(
        id,
        "failed",
        &json!({"on":"2026-11-20","responsible":"firm","disputed":true}),
    );
    // A retry and out-of-order arrival must not lose the agreement or multiply the failure.
    for report in [&fail, &fail, &agree] {
        let (status, body) = submit(&c, &evidence, report, "field-east-test-token").await;
        assert!((200..300).contains(&status), "{body}");
        assert!(body.get("tariff_reference").is_none(), "{body}");
    }
    let mut changed = fail.clone();
    changed["data"]["responsible"] = json!("customer");
    assert_eq!(
        submit(&c, &evidence, &changed, "field-east-test-token")
            .await
            .0,
        409
    );
    let (_, case) = c.call("GET", &base, None).await;
    assert_eq!(case["evidence"].as_array().unwrap().len(), 2);
    assert_eq!(case["state"], "review");
    let approve = format!("{base}/approval");
    assert_eq!(submit(&c, &approve, &json!({}), CRM_TOKEN).await.0, 403);
    assert_eq!(submit(&c, &approve, &json!({}), TOKEN).await.0, 409);
    assert!(
        c.raw("GET", &base, None, Some(BI_TOKEN))
            .await
            .0
            .is_client_error()
    );
    let decision = json!({
        "provider_responsible": true,
        "reason": "Einsatzleitung bestätigt den ausgefallenen Besuch."
    });
    let (status, case) = submit(&c, &format!("{base}/decision"), &decision, TOKEN).await;
    assert_eq!(status, 200, "{case}");
    assert_eq!(case["amount"], "12.00");
    let empty = json!({});
    let (a, b) = tokio::join!(
        submit(&c, &approve, &empty, TOKEN),
        submit(&c, &approve, &empty, TOKEN)
    );
    for (status, case) in [a, b] {
        assert_eq!(status, 200, "{case}");
        assert_eq!(case["state"], "approved");
    }
    retry_after_acknowledgement_failure(&c).await;
    let event = telco_events::subscription::APPOINTMENT_CREDIT_APPROVED;
    let events: Vec<Value> = sqlx::query_scalar("SELECT data FROM events WHERE type=$1")
        .bind(event)
        .fetch_all(&c.contracts)
        .await
        .unwrap();
    assert_eq!(events, vec![json!({"id":subscription,"case_id":id})]);
    let path = format!("/compensations/{id}");
    let receipt = || c.raw("GET", &path, None, Some("test-outage-receipt-token"));
    assert_eq!(receipt().await.0, 404, "not accepted yet");
    let (_, case) = c.call("GET", &base, None).await;
    assert_eq!(case["booking_status"], "pending", "{case}");
    c.set_today(date!(2026 - 11 - 24)).await;
    let handed = c.accounts.lines(&account, "entschaedigung/");
    assert_eq!(handed.len(), 1, "{handed:?}");
    assert_eq!(handed[0]["net_amount"]["value"], "-12.00");
    let (_, receipt) = receipt().await;
    assert_eq!(receipt["amount"], "12.00");
    assert_eq!(receipt["account"], account);
    assert_eq!(receipt["reference"], format!("entschaedigung/{id}"));
    let (_, case) = c.call("GET", &base, None).await;
    assert_eq!(case["booking_status"], "posted", "{case}");
    assert_eq!(case["reference"], receipt["reference"]);
    c.finish().await;
}

#[tokio::test]
async fn only_the_bound_reporter_can_supply_evidence() {
    let Some(c) = common::ctx(date!(2026 - 11 - 23)).await else {
        return;
    };
    let (_, id, _) = create(&c, "operator").await;
    let base = format!("/appointment-cases/{id}");
    let agree = report(id, "confirmed", &json!({"on":"2026-11-20"}));
    assert_eq!(
        submit(&c, &format!("{base}/evidence"), &agree, CRM_TOKEN)
            .await
            .0,
        403
    );
    let (_, case) = c.call("GET", &base, None).await;
    assert!(case["evidence"].as_array().unwrap().is_empty());
    c.finish().await;
}
