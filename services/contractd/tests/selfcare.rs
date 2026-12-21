//! Public declarations, durable mail dispatch and the customer boundary.
mod common;

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::post,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::auth::{Key, Keys, Role};
use time::macros::date;
use tower::ServiceExt;
use uuid::Uuid;

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    content: &str,
    data: String,
) -> (StatusCode, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, content);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::from(data)).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.into()).unwrap())
}
async fn customer(
    app: &Router,
    method: &str,
    path: &str,
    payload: Option<Value>,
) -> (StatusCode, Value) {
    let (code, text) = request(
        app,
        method,
        path,
        Some("portal-customer-012345"),
        "application/json",
        payload.map_or_else(String::new, |v| v.to_string()),
    )
    .await;
    (code, serde_json::from_str(&text).unwrap_or(Value::Null))
}
fn portal(c: &common::Ctx, account: &str) -> Router {
    contractd::router(
        c.state.clone(),
        Keys(std::sync::Arc::new(vec![Key {
            name: "portal".into(),
            role: Role::Customer(account.parse().unwrap()),
            secret: "portal-customer-012345".into(),
            scope: telco_service::filter::Scope::ALL,
        }])),
        None,
    )
}
async fn approve(c: &common::Ctx, contract: &str) {
    assert!(
        c.call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({"approved_on":"2026-10-03"}))
        )
        .await
        .0
        .is_success()
    );
}
#[tokio::test]
async fn signed_out_receipt_replays_and_review_uses_the_original_received_date() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (_, account, contract) = c.signup().await;
    approve(&c, &contract).await;
    let (_, page) = request(
        &c.app,
        "GET",
        "/kuendigen",
        None,
        "text/html",
        String::new(),
    )
    .await;
    assert!(page.contains("Jetzt kündigen"));
    let id = page
        .split("name=\"id\" value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let body = format!(
        "id={id}&name=Erika+Mustermann&email=erika%40example.test&contract=K-1&kind=ordinary&requested_on=&reason="
    );
    let send = |input: String| {
        request(
            &c.app,
            "POST",
            "/kuendigen",
            None,
            "application/x-www-form-urlencoded",
            input,
        )
    };
    let (a, b) = tokio::join!(send(body.clone()), send(body.clone()));
    assert_eq!(a, b);
    assert_eq!(a.0, 200);
    assert!(a.1.contains("K-1"));
    verify_download(&c.app, &body, &a.1).await;
    assert_eq!(send(body.replace("K-1", "K-2")).await.0, 409);
    let before: Option<time::Date> =
        sqlx::query_scalar("SELECT termination_received_on FROM contracts WHERE id=$1")
            .bind(contract.parse::<Uuid>().unwrap())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(before, None);
    let app = portal(&c, &account);
    assert_eq!(
        customer(&app, "GET", "/selfcare/service", None).await.1["receipts"],
        json!([])
    );
    c.clock.set(date!(2026 - 11 - 09));
    let cmd = json!({"accepted":true,"contract":contract,"verification":"Identität und Vertragsreferenz geprüft."});
    let route = format!("/selfcare/cancellations/{id}/decision");
    let result = c.call("POST", &route, Some(cmd.clone())).await;
    assert_eq!(result.0, 200, "{}", result.1);
    assert_eq!(result, c.call("POST", &route, Some(cmd)).await);
    let stored: time::Date =
        sqlx::query_scalar("SELECT termination_received_on FROM contracts WHERE id=$1")
            .bind(contract.parse::<Uuid>().unwrap())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(stored, date!(2026 - 11 - 05));
    let (status, view) = customer(&app, "GET", "/selfcare/service", None).await;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["receipts"][0]["status"], "accepted");
    assert_eq!(view["receipts"][0]["text"], a.1);
    assert_eq!(
        view["receipts"][0]["effective_on"],
        result.1["result"]["effective"]
    );
    let read_path = format!("/selfcare/mailbox/{id}/read?kind=cancellation");
    assert_eq!(customer(&app, "PUT", &read_path, None).await.0, 204);
    let (_, fresh) = customer(&app, "GET", "/selfcare/service", None).await;
    assert_eq!(fresh["receipts"][0]["read_on"], "2026-11-09");
    let (_, other, _) = c.signup().await;
    assert_eq!(
        customer(&portal(&c, &other), "PUT", &read_path, None)
            .await
            .0,
        404
    );
    verify_delivery(&c, &a.1).await;
    c.finish().await;
}
async fn verify_download(app: &Router, input: &str, receipt: &str) {
    use base64::Engine;
    let req = Request::post("/kuendigen")
        .header(header::ACCEPT, "text/html")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(input.to_owned()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), 200);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let page = std::str::from_utf8(&bytes).unwrap();
    assert!(page.contains("Beleg als Text speichern"));
    let data = page
        .split("base64,")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap(),
        receipt.as_bytes()
    );
}
use telco_service::clock::Clock;
async fn verify_delivery(c: &common::Ctx, receipt: &str) {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let calls = seen.clone();
    let server = Router::new().route(
        "/send",
        post(
            move |headers: axum::http::HeaderMap, Json(msg): Json<Value>| {
                let calls = calls.clone();
                async move {
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer private-token");
                    assert_eq!(
                        headers["idempotency-key"].to_str().unwrap(),
                        msg["id"].as_str().unwrap()
                    );
                    let mut calls = calls.lock().unwrap();
                    calls.push(msg);
                    if calls.len() == 1 {
                        (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null))
                    } else {
                        (StatusCode::OK, Json(json!({"reference":"accepted-01"})))
                    }
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/send", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let client = reqwest::Client::new();
    assert_eq!(
        contractd::mail::dispatch(&c.pool, &client, &url, "private-token")
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE cancellation_declarations SET next_attempt=received_at")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        contractd::mail::dispatch(&c.pool, &client, &url, "private-token")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        contractd::mail::dispatch(&c.pool, &client, &url, "private-token")
            .await
            .unwrap(),
        0
    );
    let calls = seen.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[0]["text"], receipt);
    task.abort();
}

#[tokio::test]
async fn service_observations_keep_estimates_and_network_confirmation_distinct() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (_, account, contract) = c.signup().await;
    approve(&c, &contract).await;
    let (code,v)=c.call("POST",&format!("/contracts/{contract}/subscriptions"),Some(json!({"plan":"glasfaser-1000","book_version":"example-fibre@2026-11","product":"Glasfaser"}))).await;
    assert_eq!(code, 201, "{v}");
    let sub = v["id"].as_str().unwrap();
    assert!(
        c.call(
            "POST",
            &format!("/subscriptions/{sub}/activation"),
            Some(json!({"on":"2026-10-05"}))
        )
        .await
        .0
        .is_success()
    );
    let app = portal(&c, &account);
    let id = Uuid::now_v7();
    let block = format!("/selfcare/subscriptions/{sub}/blocks/{id}");
    let cmd = json!({"category":"premium","blocked":true});
    assert_eq!(
        customer(&app, "PUT", &block, Some(cmd.clone())).await.1["status"],
        "requested"
    );
    let (_, other, _) = c.signup().await;
    assert_eq!(
        customer(&portal(&c, &other), "PUT", &block, Some(cmd))
            .await
            .0,
        404
    );
    let report = format!("/selfcare/subscriptions/{sub}/facts/{}", Uuid::now_v7());
    let outage = json!({"date":"2026-11-02","next_step":"Technik prüft die Leitung.","expected_on":"2026-11-10","fact":{"kind":"outage","incident":Uuid::now_v7(),"status":"reported","reported_on":"2026-11-02","eligible":true,"claimed_cents":1500,"monthly_fee_cents":4000,"reduction_cents":500}});
    assert_eq!(c.call("PUT", &report, Some(outage.clone())).await.0, 204);
    assert_eq!(c.call("PUT", &report, Some(outage)).await.0, 204);
    let read = format!("/selfcare/mailbox/{id}/read?kind=block&version=");
    assert_eq!(
        customer(&app, "PUT", &format!("{read}requested"), None)
            .await
            .0,
        204
    );
    let confirm = json!({"date":"2026-11-09","fact":{"kind":"selective-block","request":id}});
    assert!(
        c.call(
            "PUT",
            &format!("/selfcare/subscriptions/{sub}/facts/{}", Uuid::now_v7()),
            Some(confirm)
        )
        .await
        .0
        .is_success()
    );
    let (code, v) = customer(&app, "GET", "/selfcare/service", None).await;
    assert_eq!(code, 200, "{v}");
    let line = &v["subscriptions"][0];
    assert_eq!(line["outage"]["estimate_cents"], 2500);
    assert_eq!(line["outage"]["claimed_cents"], 1500);
    assert_eq!(line["outage"]["source"], "Netzbetrieb");
    assert_eq!(line["outage"]["expected_on"], "2026-11-10");
    assert_eq!(
        line["timeline"][0]["next_step"],
        "Technik prüft die Leitung."
    );
    assert!(line["outage"]["booked_cents"].is_null());
    assert!(line["porting"].is_null());
    assert_eq!(line["selective_blocks"][0]["status"], "confirmed");
    assert_eq!(v["receipts"][0]["id"], id.to_string());
    assert!(v["receipts"][0]["read_on"].is_null());
    assert_eq!(
        customer(&app, "PUT", &format!("{read}requested"), None)
            .await
            .0,
        404
    );
    assert_eq!(
        customer(&app, "PUT", &format!("{read}confirmed"), None)
            .await
            .0,
        204
    );
    verify_notice(&c, &app, sub).await;
    verify_arrears(&c, &app, sub).await;
    c.finish().await;
}

async fn verify_arrears(c: &common::Ctx, app: &Router, sub: &str) {
    let url = format!("/selfcare/subscriptions/{sub}/facts/{}", Uuid::now_v7());
    let mut arrears = json!({"date":"2026-11-09","fact":{"kind":"arrears","status":"warned","amount_cents":1000,"disputed_cents":1001,"reference":"notice-4"}});
    assert_eq!(c.call("PUT", &url, Some(arrears.clone())).await.0, 422);
    arrears["fact"]["disputed_cents"] = json!(1000);
    assert_eq!(c.call("PUT", &url, Some(arrears)).await.0, 204);
    let (_, view) = customer(app, "GET", "/selfcare/service", None).await;
    let balance = &view["subscriptions"][0]["arrears"];
    assert_eq!(balance["amount_cents"], 1000);
    assert_eq!(balance["disputed_cents"], 1000);
}

async fn verify_notice(c: &common::Ctx, app: &Router, sub: &str) {
    let id = Uuid::now_v7();
    let url = format!("/selfcare/subscriptions/{sub}/facts/{id}");
    let mut notice = json!({"date":"2026-11-09","fact":{"kind":"notice","title":"Sperrandrohung","text":"Ihre Frist endet am 24.11.","sender":"Kundenservice","dispatch_reference":"dispatch-13"}});
    assert_eq!(c.call("PUT", &url, Some(notice.clone())).await.0, 204);
    notice["fact"]["text"] = json!("Geändert");
    assert_eq!(c.call("PUT", &url, Some(notice)).await.0, 409);
    let (_, v) = customer(app, "GET", "/selfcare/service", None).await;
    let receipt = v["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id.to_string())
        .unwrap();
    assert_eq!(receipt["status"], "dispatched");
    assert_eq!(receipt["dispatch_reference"], "dispatch-13");
    assert!(receipt["read_on"].is_null());
    assert_eq!(
        customer(
            app,
            "PUT",
            &format!("/selfcare/mailbox/{id}/read?kind=block&version=requested"),
            None
        )
        .await
        .0,
        404
    );
    let block = format!("/selfcare/subscriptions/{sub}/blocks/{id}");
    assert_eq!(
        customer(
            app,
            "PUT",
            &block,
            Some(json!({"category":"premium","blocked":true}))
        )
        .await
        .0,
        200
    );
    assert_eq!(
        customer(
            app,
            "PUT",
            &format!("/selfcare/mailbox/{id}/read?kind=notice"),
            None
        )
        .await
        .0,
        204
    );
    let (_, fresh) = customer(app, "GET", "/selfcare/service", None).await;
    let receipts = fresh["receipts"].as_array().unwrap();
    let shared = receipts
        .iter()
        .filter(|r| r["id"] == id.to_string())
        .collect::<Vec<_>>();
    assert_eq!(shared.len(), 2);
    assert!(
        shared
            .iter()
            .any(|r| r["type"] == "notice" && r["read_on"].is_string())
    );
    assert!(
        shared
            .iter()
            .any(|r| r["type"] == "block" && r["read_on"].is_null())
    );
}
#[tokio::test]
async fn anonymous_intake_limits_new_declarations_and_preserves_the_existing_receipt() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let content = "application/x-www-form-urlencoded";
    let input = |id: Uuid| {
        format!("id={id}&name=Ina&contract=Faser&email=ina%40example.test&kind=ordinary")
    };
    let first = input(Uuid::now_v7());
    let post = |data: String| request(&c.app, "POST", "/kuendigen", None, content, data);
    let accepted = post(first.clone()).await;
    assert_eq!(accepted.0, 200);
    for _ in 1..8 {
        assert_eq!(post(input(Uuid::now_v7())).await.0, 200);
    }
    assert_eq!(post(input(Uuid::now_v7())).await.0, 429);
    assert_eq!(post(first).await, accepted);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cancellation_declarations")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(count, 8);
    c.finish().await;
}

#[tokio::test]
async fn extraordinary_declaration_requires_grounds_and_a_reviewed_effective_date() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (_, _, contract) = c.signup().await;
    approve(&c, &contract).await;
    let id = Uuid::now_v7();
    let form =
        format!("id={id}&name=Ina&email=ina%40example.test&contract=Leitung&kind=extraordinary");
    let post = |body| {
        request(
            &c.app,
            "POST",
            "/kuendigen",
            None,
            "application/x-www-form-urlencoded",
            body,
        )
    };
    let invalid = post(form.clone()).await;
    assert_eq!(invalid.0, 422);
    assert!(invalid.1.contains("aria-invalid=\"true\""));
    assert_eq!(post(format!("{form}&reason=Totalausfall")).await.0, 200);
    let route = format!("/selfcare/cancellations/{id}/decision");
    let mut cmd = json!({"accepted":true,"contract":contract,"verification":"Nachweis geprüft."});
    assert_eq!(c.call("POST", &route, Some(cmd.clone())).await.0, 422);
    cmd["effective_on"] = json!("2026-11-12");
    let (code, decision) = c.call("POST", &route, Some(cmd)).await;
    assert_eq!(code, 200, "{decision}");
    assert_eq!(decision["result"]["basis"], "extraordinary-reviewed");
    assert_eq!(decision["result"]["effective"], "2026-11-12");
    c.finish().await;
}

async fn outage_line(c: &common::Ctx) -> (String, String) {
    let (_, account, contract) = c.signup().await;
    approve(c, &contract).await;
    let (status, line) = c.call("POST", &format!("/contracts/{contract}/subscriptions"),
        Some(json!({"plan":"glasfaser-1000","book_version":"example-fibre@2026-11","product":"Glasfaser"}))).await;
    assert_eq!(status, 201, "{line}");
    let sub = line["id"].as_str().unwrap().to_owned();
    let (status, result) = c
        .call(
            "POST",
            &format!("/subscriptions/{sub}/activation"),
            Some(json!({"on":"2026-10-05"})),
        )
        .await;
    assert!(status.is_success(), "{result}");
    (account, sub)
}

fn outage_fact(case: Uuid, status: &str, stamp: &str) -> Value {
    json!({"date":&stamp[..10],"fact":{"kind":"outage","incident":case,"status":status,"reported_on":"2026-11-02","observed_at":stamp}})
}
fn reviewed_outage() -> Value {
    json!({"total_loss":"yes","replacement":"no","customer_responsible":"no","statutory_exclusion":"no",
        "force_majeure":"no","consumer":"yes","fixed_fibre_fee":"yes","prior_settlement":"no","offsets_resolved":"yes",
        "settlement_consent":"yes","monthly_fee_cents":6000,"reduction_cents":400,"fee_reference":"Tarifbeleg-1",
        "evidence_reference":"Nachweis-1","reason":"Geprüfte Störungsakte","owner":"Privates Team"})
}
async fn fault(c: &common::Ctx, sub: &str, id: Uuid, cmd: Value) -> (StatusCode, Value) {
    c.raw(
        "PUT",
        &format!("/selfcare/subscriptions/{sub}/facts/{id}"),
        Some(cmd.to_string()),
        Some("test-fault-desk-token"),
    )
    .await
}
async fn submit_review(c: &common::Ctx, case: Uuid, revision: i64, cmd: Value) -> Value {
    let (status, body) = c
        .call(
            "PUT",
            &format!("/outage-cases/{case}/reviews/{revision}"),
            Some(cmd),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    body
}

async fn check_claim_receipts(
    c: &common::Ctx,
    account: &str,
    sub: &str,
    case: Uuid,
) -> (Router, String) {
    let portal_app = portal(c, account);
    let path = format!("/selfcare/subscriptions/{sub}/outages/{case}");
    let claim = Uuid::now_v7();
    let intake = format!("{path}/claims/{claim}");
    let (status, receipt) = customer(&portal_app, "PUT", &intake, Some(json!({}))).await;
    assert_eq!(status, 200, "{receipt}");
    assert_eq!(receipt["claim"]["id"], claim.to_string());
    assert_eq!(receipt["claim"]["received_on"], "2026-11-09");
    assert_eq!(receipt["state"], "received");
    assert_eq!(
        customer(&portal_app, "PUT", &intake, Some(json!({})))
            .await
            .1["claim"],
        receipt["claim"]
    );
    let (_, foreign, _) = c.signup().await;
    assert_eq!(
        customer(&portal(c, &foreign), "GET", &path, None).await.0,
        404
    );
    assert_eq!(
        customer(&portal(c, &foreign), "PUT", &intake, Some(json!({})))
            .await
            .0,
        404
    );
    let other = Uuid::now_v7();
    let phone = format!("/outage-cases/{case}/claims/{other}");
    let mut transcript = json!({"channel":"phone","received_at":"2026-11-06T15:45:00+01:00","reference":"Telefonakte"});
    assert_eq!(
        c.call("PUT", &phone, Some(transcript.clone())).await.1["claim"]["id"],
        other.to_string()
    );
    transcript["reference"] = json!("anderer Nachweis");
    assert_eq!(c.call("PUT", &phone, Some(transcript)).await.0, 409);
    (portal_app, path)
}

#[tokio::test]
async fn outage_claims_replay_across_channels_and_freeze_one_revision() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (account, sub) = outage_line(&c).await;
    let case = Uuid::now_v7();
    let report = Uuid::now_v7();
    let binding = outage_fact(case, "reported", "2026-11-02T08:00:00+01:00");
    let rejected = json!({"date":"2026-11-02","fact":{"kind":"switch","status":"scheduled"}});
    assert_eq!(fault(&c, &sub, report, rejected).await.0, 403);
    assert_eq!(fault(&c, &sub, report, binding.clone()).await.0, 204);
    assert_eq!(fault(&c, &sub, report, binding.clone()).await.0, 204);
    let (code, _) = c
        .call(
            "PUT",
            &format!("/selfcare/subscriptions/{sub}/facts/{}", Uuid::now_v7()),
            Some(binding.clone()),
        )
        .await;
    assert_eq!(code, 409);
    let mut money = binding;
    money["fact"]["approved_cents"] = json!(50000);
    assert_eq!(fault(&c, &sub, Uuid::now_v7(), money).await.0, 403);
    let (portal_app, path) = check_claim_receipts(&c, &account, &sub, case).await;
    let review = reviewed_outage();
    let interim = submit_review(&c, case, 1, review.clone()).await;
    assert_eq!(interim["state"], "review");
    assert_eq!(interim["estimate_cents"], 3200);
    assert_eq!(interim["through"], "2026-11-08");
    assert!(interim["assessment_cents"].is_null());
    let fix = Uuid::now_v7();
    assert_eq!(
        fault(
            &c,
            &sub,
            fix,
            outage_fact(case, "fixed", "2026-11-08T00:00:00+01:00")
        )
        .await
        .0,
        204
    );
    let (status, _) = c
        .call(
            "POST",
            &format!("/outage-cases/{case}/approval"),
            Some(json!({"expected_revision":2})),
        )
        .await;
    assert_eq!(status, 409);
    let ready = submit_review(&c, case, 3, review.clone()).await;
    assert_eq!(ready["assessment_cents"], 2000, "{ready}");
    check_queue_state(&c, case, "proposed").await;
    let conflicting = Uuid::now_v7();
    assert_eq!(
        fault(
            &c,
            &sub,
            conflicting,
            outage_fact(case, "fixed", "2026-11-08T09:00:00+01:00")
        )
        .await
        .0,
        204
    );
    check_queue_state(&c, case, "review").await;
    let current = submit_review(&c, case, 5, review.clone()).await;
    assert_eq!(current["state"], "review");
    let mut resolved = review;
    resolved["resolved_report"] = json!(report);
    resolved["resolved_repair"] = json!(fix);
    let ready = submit_review(&c, case, 6, resolved).await;
    assert_eq!(ready["breakdown"]["gross_cents"], 2400);
    let decide = format!("/outage-cases/{case}/approval");
    let command = Some(json!({"expected_revision":7}));
    let (a, b) = tokio::join!(
        c.call("POST", &decide, command.clone()),
        c.call("POST", &decide, command)
    );
    assert_eq!(a.0, 200, "{}", a.1);
    assert_eq!(b.0, 200, "{}", b.1);
    let (_, pending) = customer(&portal_app, "GET", &path, None).await;
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["approved_cents"], 2000);
    check_queue_state(&c, case, "pending").await;
    assert!(pending["reference"].is_null());
    assert_eq!(pending["claims"].as_array().unwrap().len(), 2);
    assert!(pending.get("review").is_none());
    assert!(!pending.to_string().contains("Privates Team"));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM events WHERE type='de.telco.subscription.outage-credit-approved'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    c.finish().await;
}

#[tokio::test]
async fn outage_external_payments_zero_and_unresolved_evidence_are_distinct() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (account, sub) = outage_line(&c).await;
    let case = Uuid::now_v7();
    assert_eq!(
        fault(
            &c,
            &sub,
            Uuid::now_v7(),
            outage_fact(case, "reported", "2026-11-02T08:00:00+01:00")
        )
        .await
        .0,
        204
    );
    assert_eq!(
        fault(
            &c,
            &sub,
            Uuid::now_v7(),
            outage_fact(case, "fixed", "2026-11-08T00:00:00+01:00")
        )
        .await
        .0,
        204
    );
    let path = format!("/selfcare/subscriptions/{sub}/outages/{case}");
    let portal_app = portal(&c, &account);
    assert_eq!(
        customer(
            &portal_app,
            "PUT",
            &format!("{path}/claims/{}", Uuid::now_v7()),
            Some(json!({}))
        )
        .await
        .0,
        200
    );
    let mut zero = reviewed_outage();
    zero["reduction_cents"] = json!(2400);
    assert_eq!(submit_review(&c, case, 2, zero).await["state"], "zero");
    let mut uncertain = reviewed_outage();
    uncertain["total_loss"] = json!("unknown");
    assert_eq!(
        submit_review(&c, case, 3, uncertain).await["state"],
        "review"
    );
    let mut excluded = reviewed_outage();
    excluded["statutory_exclusion"] = json!("yes");
    assert_eq!(submit_review(&c, case, 4, excluded).await["state"], "zero");
    let mut previous = reviewed_outage();
    previous["prior_settlement"] = json!("unknown");
    assert_eq!(
        submit_review(&c, case, 5, previous.clone()).await["state"],
        "external"
    );
    previous["prior_settlement"] = json!("yes");
    previous["settlement_reference"] = json!("Teil-1");
    previous["settlement_cents"] = json!(500);
    assert_eq!(
        submit_review(&c, case, 6, previous.clone()).await["external_settled"],
        false
    );
    let partial = submit_review(&c, case, 7, reviewed_outage()).await;
    assert_eq!(partial["state"], "external");
    assert_eq!(partial["external_resolution"]["cents"], 500);
    previous["settlement_reference"] = json!("Ausgleich-1");
    previous["settlement_cents"] = json!(2000);
    previous["settlement_complete"] = json!(true);
    assert_eq!(
        submit_review(&c, case, 8, previous).await["external_settled"],
        true
    );
    assert_eq!(
        submit_review(&c, case, 9, reviewed_outage()).await["state"],
        "external"
    );
    assert_eq!(
        c.call(
            "POST",
            &format!("/outage-cases/{case}/approval"),
            Some(json!({"expected_revision":10}))
        )
        .await
        .0,
        409
    );
    let (_, proof) = customer(&portal_app, "GET", &path, None).await;
    assert!(proof["reference"].is_null());
    assert!(proof["approved_cents"].is_null());
    assert!(!proof.to_string().contains("Ausgleich-1"));
    c.finish().await;
}
#[tokio::test]
async fn historical_assertions_and_overlapping_incidents_block_an_additional_award() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (account, sub) = outage_line(&c).await;
    let case = Uuid::now_v7();
    let snapshot = json!({"date":"2026-11-08","fact":{"kind":"outage","incident":case,"status":"fixed",
        "reported_on":"2026-11-02","approved_cents":2000,"booked_cents":2000,"reference":"Unbestätigter Fremdbeleg"}});
    let input = format!("/selfcare/subscriptions/{sub}/facts/{}", Uuid::now_v7());
    assert_eq!(c.call("PUT", &input, Some(snapshot)).await.0, 204);
    let portal_app = portal(&c, &account);
    let (_, previous) = customer(&portal_app, "GET", "/selfcare/service", None).await;
    assert_eq!(previous["subscriptions"][0]["outage"]["booked_cents"], 2000);
    for (status, stamp) in [
        ("reported", "2026-11-02T08:00:00+01:00"),
        ("fixed", "2026-11-08T00:00:00+01:00"),
    ] {
        assert_eq!(
            fault(&c, &sub, Uuid::now_v7(), outage_fact(case, status, stamp))
                .await
                .0,
            204
        );
    }
    let (_, transferred) = customer(&portal_app, "GET", "/selfcare/service", None).await;
    let tile = &transferred["subscriptions"][0]["outage"];
    assert_eq!(tile["managed"], true);
    assert!(tile["booked_cents"].is_null());
    assert!(tile["approved_cents"].is_null());
    let path = format!(
        "/selfcare/subscriptions/{sub}/outages/{case}/claims/{}",
        Uuid::now_v7()
    );
    assert_eq!(
        customer(&portal_app, "PUT", &path, Some(json!({}))).await.0,
        200
    );
    let review = submit_review(&c, case, 2, reviewed_outage()).await;
    assert_eq!(review["state"], "external");
    assert!(
        review["decision_reason"]
            .as_str()
            .unwrap()
            .contains("Ausgleich")
    );
    // A new provider UUID on the same line and period still represents a possible duplicate.
    let duplicate = Uuid::now_v7();
    assert_eq!(
        fault(
            &c,
            &sub,
            Uuid::now_v7(),
            outage_fact(duplicate, "reported", "2026-11-02T09:00:00+01:00")
        )
        .await
        .0,
        204
    );
    let path = format!(
        "/selfcare/subscriptions/{sub}/outages/{duplicate}/claims/{}",
        Uuid::now_v7()
    );
    assert_eq!(
        customer(&portal_app, "PUT", &path, Some(json!({}))).await.0,
        200
    );
    let review = submit_review(&c, duplicate, 1, reviewed_outage()).await;
    assert_eq!(review["state"], "external");
    assert!(
        review["decision_reason"]
            .as_str()
            .unwrap()
            .contains("überschneiden")
    );
    let future = format!("/outage-cases/{duplicate}/claims/{}", Uuid::now_v7());
    assert_eq!(c.call("PUT",&future,Some(json!({"channel":"phone","received_at":"2026-11-09T23:00:00+01:00","reference":"Kanal"}))).await.0,422);
    c.finish().await;
}

async fn check_queue_state(c: &common::Ctx, case: Uuid, state: &str) {
    let (status, queue) = c.call("GET", "/outage-cases", None).await;
    assert_eq!(status, 200, "{queue}");
    let row = &queue["cases"][0];
    assert_eq!(row["id"], case.to_string());
    assert_eq!(row["state"], state);
    assert_eq!(row["owner"], "Privates Team");
    assert!(!row.to_string().contains("Geprüfte Störungsakte"));
    if state == "review" {
        assert!(
            row["reason"].is_null(),
            "a stale review has no current decision"
        );
    }
}

async fn receipt_get(app: &Router, path: &str, token: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn transcribed_claims_preserve_each_berlin_instant_and_replay_after_clock_correction() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (_, sub) = outage_line(&c).await;
    let case = Uuid::now_v7();
    let report = json!({"date":"2026-10-24","fact":{"kind":"outage","incident":case,
        "status":"reported","reported_on":"2026-10-24","observed_at":"2026-10-24T09:00:00+02:00"}});
    assert_eq!(fault(&c, &sub, Uuid::now_v7(), report).await.0, 204);

    let claims = format!("/outage-cases/{case}/claims");
    for (stamp, expected) in [
        (
            "2026-10-25T00:30:00+02:00",
            time::macros::datetime!(2026-10-24 22:30 UTC),
        ),
        (
            "2026-10-25T02:30:00+02:00",
            time::macros::datetime!(2026-10-25 00:30 UTC),
        ),
        (
            "2026-10-25T02:30:00+01:00",
            time::macros::datetime!(2026-10-25 01:30 UTC),
        ),
    ] {
        let id = Uuid::now_v7();
        let url = format!("{claims}/{id}");
        let transcript = json!({"channel":"phone","reference":"Telefonakte","received_at":stamp});
        let (status, accepted) = c.call("PUT", &url, Some(transcript.clone())).await;
        assert_eq!(status, 200, "{accepted}");
        let receipt = &accepted["claim"];
        assert_eq!(receipt["id"], id.to_string());
        assert_eq!(receipt["received_on"], "2026-10-25");
        let recorded = time::OffsetDateTime::parse(
            receipt["received_at"].as_str().unwrap(),
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        assert_eq!(recorded, expected);

        c.clock.set(date!(2026 - 10 - 24));
        let (status, replayed) = c.call("PUT", &url, Some(transcript.clone())).await;
        assert_eq!(status, 200, "{replayed}");
        assert_eq!(&replayed["claim"], receipt);
        let unused = format!("{claims}/{}", Uuid::now_v7());
        assert_eq!(c.call("PUT", &unused, Some(transcript)).await.0, 422);
        if stamp == "2026-10-25T02:30:00+02:00" {
            let other_hour = json!({"channel":"phone","reference":"Telefonakte",
                "received_at":"2026-10-25T02:30:00+01:00"});
            assert_eq!(c.call("PUT", &url, Some(other_hour)).await.0, 409);
        }
        c.clock.set(date!(2026 - 11 - 09));
    }
    let (status, case_view) = c.call("GET", &format!("/outage-cases/{case}"), None).await;
    assert_eq!(status, 200, "{case_view}");
    assert_eq!(case_view["claims"].as_array().unwrap().len(), 3);
    c.finish().await;
}

async fn check_customer_receipts(
    c: &common::Ctx,
    account: &str,
    sub: &str,
    case: Uuid,
    receipts: [&Value; 2],
) {
    let subscriber = portal(c, account);
    let token = "portal-customer-012345";
    let path = |subscription: &str, incident, key: &str| {
        format!("/selfcare/subscriptions/{subscription}/outages/{incident}/claims/{key}")
    };
    for receipt in receipts {
        let key = receipt["id"].as_str().unwrap();
        let (status, found) = receipt_get(&subscriber, &path(sub, case, key), token).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(&found, receipt);
    }

    let key = receipts[0]["id"].as_str().unwrap();
    let foreign = portal(c, &Uuid::new_v4().to_string());
    let missing = receipt_get(
        &subscriber,
        &path(sub, case, &Uuid::new_v4().to_string()),
        token,
    )
    .await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    for (app, url) in [
        (&foreign, path(sub, case, key)),
        (&subscriber, path(&Uuid::new_v4().to_string(), case, key)),
        (&subscriber, path(sub, Uuid::new_v4(), key)),
        (&subscriber, path(sub, case, "invalid")),
    ] {
        assert_eq!(receipt_get(app, &url, token).await, missing);
    }
    assert_eq!(
        receipt_get(&c.app, &path(sub, case, key), common::TOKEN)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn exact_claim_lookup_recovers_the_original_beyond_the_display_limit() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (account, sub) = outage_line(&c).await;
    let case = Uuid::now_v7();
    assert_eq!(
        fault(
            &c,
            &sub,
            Uuid::now_v7(),
            outage_fact(case, "reported", "2026-11-02T08:00:00+01:00")
        )
        .await
        .0,
        204
    );
    let transcript = json!({"channel":"phone","reference":"correspondence-17","received_at":"2026-11-06T12:30:00+01:00"});
    for _ in 0..50 {
        let url = format!("/outage-cases/{case}/claims/{}", Uuid::now_v7());
        let (status, response) = c.call("PUT", &url, Some(transcript.clone())).await;
        assert_eq!(status, 200, "{response}");
    }
    let request_id = Uuid::now_v7();
    let portal_app = portal(&c, &account);
    let (status, latest) = customer(
        &portal_app,
        "PUT",
        &format!("/selfcare/subscriptions/{sub}/outages/{case}/claims/{request_id}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 200, "{latest}");
    let listed = latest["claims"].as_array().unwrap();
    assert_eq!(listed.len(), 50);
    assert!(listed.iter().all(|r| r["id"] != request_id.to_string()));
    let url = format!("/outage-claims/{request_id}");
    let phone = &listed[0];
    let phone_url = format!("/outage-claims/{}", phone["id"].as_str().unwrap());
    let (status, phone_lookup) = receipt_get(&c.app, &phone_url, common::TOKEN).await;
    assert_eq!(status, 200);
    assert_eq!(phone_lookup, json!({"case_id":case,"claim":phone}));
    assert_eq!(phone["channel"], "phone");
    assert_eq!(phone["received_on"], "2026-11-06");
    assert!(!phone_lookup.to_string().contains("correspondence-17"));
    let (status, found) = receipt_get(&c.app, &url, common::TOKEN).await;
    assert_eq!(status, 200, "{found}");
    assert_eq!(found, json!({"case_id":case, "claim":latest["claim"]}));
    assert_eq!(found["claim"]["id"], request_id.to_string());
    assert_eq!(found["claim"].as_object().unwrap().len(), 4);
    for field in ["id", "channel", "received_on", "received_at"] {
        assert!(found["claim"].get(field).is_some());
    }
    check_customer_receipts(&c, &account, &sub, case, [&latest["claim"], phone]).await;
    let (foreign_status, refused) = receipt_get(&portal_app, &url, "portal-customer-012345").await;
    assert_eq!(foreign_status, 403, "{refused}");
    let (unseen_status, unseen) = receipt_get(
        &c.app,
        &format!("/outage-claims/{}", Uuid::now_v7()),
        common::TOKEN,
    )
    .await;
    assert_eq!(unseen_status, 404, "{unseen}");
    assert_eq!(unseen["detail"], "Eingangsbeleg nicht gefunden.");
    let (malformed_status, malformed) =
        receipt_get(&c.app, "/outage-claims/invalid", common::TOKEN).await;
    assert_eq!(malformed_status, 404, "{malformed}");
    assert_eq!(malformed, unseen);
    c.finish().await;
}

#[tokio::test]
async fn outage_queue_pages_return_only_summary_fields() {
    let Some(c) = common::ctx(date!(2026 - 11 - 09)).await else {
        return;
    };
    let (_, sub) = outage_line(&c).await;
    let mut ids = Vec::new();
    for _ in 0..51 {
        let id = Uuid::new_v4();
        assert_eq!(
            fault(
                &c,
                &sub,
                Uuid::now_v7(),
                outage_fact(id, "reported", "2026-11-02T08:00:00+01:00")
            )
            .await
            .0,
            204
        );
        ids.push(id);
    }
    ids.sort_unstable();
    let (status, page) = c.call("GET", "/outage-cases", None).await;
    assert_eq!(status, 200, "{page}");
    let rows = page["cases"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    for (row, id) in rows.iter().zip(&ids) {
        assert_eq!(
            row,
            &json!({"id":id,"subscription":sub,"reported_on":"2026-11-02","state":"reported","owner":"Kundenservice","reason":null,"external_settled":false})
        );
    }
    let cursor = page["next"].as_str().unwrap();
    assert_eq!(cursor, ids[49].to_string());
    let (status, last) = c
        .call("GET", &format!("/outage-cases?after={cursor}"), None)
        .await;
    assert_eq!(status, 200, "{last}");
    assert!(last["next"].is_null());
    assert_eq!(last["cases"].as_array().unwrap().len(), 1);
    assert_eq!(last["cases"][0]["id"], ids[50].to_string());
    c.finish().await;
}
