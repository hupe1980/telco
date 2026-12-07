//! A subscriber recovers one claim and one posted credit after delivery loses its acknowledgement.
mod common;

use axum::Router;
use common::{Ctx, TOKEN};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use std::sync::Arc;
use telco_service::auth::{Key, Keys, Role};
use time::macros::date;
use uuid::Uuid;

const SUBSCRIBER: &str = "subscriber-test-token";
const FOREIGN: &str = "other-account-test-token";

async fn listen(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    (
        origin,
        tokio::spawn(async move { axum::serve(socket, router).await.unwrap() }),
    )
}

async fn request(
    method: Method,
    url: &str,
    token: &str,
    data: Option<&Value>,
) -> (StatusCode, Value) {
    let mut req = Client::new().request(method, url).bearer_auth(token);
    if let Some(data) = data {
        req = req.json(data);
    }
    let response = req.send().await.unwrap();
    let status = response.status();
    let raw = response.text().await.unwrap();
    (
        status,
        serde_json::from_str(&raw).unwrap_or(Value::String(raw)),
    )
}

async fn accepted(method: Method, url: &str, token: &str, data: Option<&Value>) -> Value {
    let (status, v) = request(method, url, token, data).await;
    assert!(status.is_success(), "{url}: {status} {v}");
    v
}

async fn fibre(c: &Ctx) -> (Uuid, Uuid) {
    let (_, account, contract) = c.signup().await;
    let (s, v) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({"approved_on":"2026-10-01"})),
        )
        .await;
    assert!(s.is_success(), "{v}");
    let (s,v)=c.call("POST",&format!("/contracts/{contract}/subscriptions"),Some(json!({"product":"Glasfaser","plan":"glasfaser-1000","book_version":"example-fibre@2026-11"}))).await;
    assert!(s.is_success(), "{v}");
    let id: Uuid = serde_json::from_value(v["id"].clone()).unwrap();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{id}/activation"),
            Some(json!({"on":"2026-10-01"})),
        )
        .await;
    assert!(s.is_success(), "{v}");
    (account.parse().unwrap(), id)
}

async fn observation(c: &Ctx, sub: Uuid, case: Uuid, status: &str, day: &str, stamp: &str) {
    let body = json!({"date":day,"fact":{"kind":"outage","incident":case,"status":status,
        "reported_on":"2026-11-02","observed_at":stamp}});
    accepted(
        Method::PUT,
        &format!(
            "{}/selfcare/subscriptions/{sub}/facts/{}",
            c.contractd_url,
            Uuid::new_v4()
        ),
        "test-fault-desk-token",
        Some(&body),
    )
    .await;
}

async fn portal(
    billing_origin: &str,
    state: contractd::AppState,
    account: Uuid,
) -> (String, [tokio::task::JoinHandle<()>; 2]) {
    let mut keys = Keys::default();
    for (name, token, owner) in [
        ("subscriber", SUBSCRIBER, account),
        ("other", FOREIGN, Uuid::new_v4()),
    ] {
        Arc::make_mut(&mut keys.0).push(Key {
            name: name.into(),
            secret: token.into(),
            role: Role::Customer(owner),
            scope: telco_service::filter::Scope::ALL,
        });
    }
    let (service, owner_server) = listen(contractd::router(state, keys, None)).await;
    let app = portald::App::new(
        billing_origin,
        &service,
        billing_origin,
        telco_service::config::Environment::Development,
    )
    .unwrap();
    let (url, portal_server) = listen(portald::router(app)).await;
    (
        format!("{url}/api/v1/portal"),
        [portal_server, owner_server],
    )
}

async fn approve_review(c: &Ctx, case: Uuid) {
    let operator = format!("{}/outage-cases/{case}", c.contractd_url);
    let current = accepted(Method::GET, &operator, TOKEN, None).await;
    let review = json!({"total_loss":"yes","replacement":"no","customer_responsible":"no","statutory_exclusion":"no",
        "force_majeure":"no","consumer":"yes","fixed_fibre_fee":"yes","prior_settlement":"no","offsets_resolved":"yes",
        "settlement_consent":"yes","monthly_fee_cents":6000,"reduction_cents":400,"fee_reference":"tariff-1",
        "evidence_reference":"record-1","reason":"Belege geprüft.","owner":"Serviceteam"});
    let reviewed = accepted(
        Method::PUT,
        &format!("{operator}/reviews/{}", current["revision"]),
        TOKEN,
        Some(&review),
    )
    .await;
    let url = format!("{operator}/approval");
    let stale = json!({"expected_revision":current["revision"]});
    assert_eq!(
        request(Method::POST, &url, TOKEN, Some(&stale)).await.0,
        StatusCode::CONFLICT
    );
    let approval = json!({"expected_revision":reviewed["revision"]});
    tokio::join!(
        accepted(Method::POST, &url, TOKEN, Some(&approval)),
        accepted(Method::POST, &url, TOKEN, Some(&approval))
    );
}

async fn lost_acknowledgement(c: &Ctx, account: Uuid, before: telco_core::Decimal) {
    sqlx::query("REVOKE INSERT ON billd.inbox FROM billd_app")
        .execute(&c.owner)
        .await
        .unwrap();
    assert!(!c.drain().await.behind.is_empty());
    let expected = before - telco_core::Decimal::new(2000, 2);
    assert_eq!(
        accountingd::ledger::balance(&c.ledger, account)
            .await
            .unwrap(),
        expected
    );
    sqlx::query("GRANT INSERT ON billd.inbox TO billd_app")
        .execute(&c.owner)
        .await
        .unwrap();
    assert!(c.drain().await.behind.is_empty());
    assert_eq!(
        accountingd::ledger::balance(&c.ledger, account)
            .await
            .unwrap(),
        expected
    );
}

async fn unavailable_booking(c: &Ctx, account: Uuid, sub: Uuid, case: Uuid, receipt: &Value) {
    let mut foreign = receipt.clone();
    foreign["account"] = json!(Uuid::new_v4());
    for (status, reply) in [
        (StatusCode::SERVICE_UNAVAILABLE, Value::Null),
        (StatusCode::OK, foreign),
    ] {
        let fake = Router::new().route(
            "/outage-credits/{id}",
            axum::routing::get(move || async move { (status, axum::Json(reply)) }),
        );
        let (origin, peer_server) = listen(fake).await;
        let mut state = c.contractd_state.clone();
        state.accounting.as_mut().unwrap().url = origin;
        let (portal, servers) = portal(&c.billd_url, state, account).await;
        let view = accepted(
            Method::GET,
            &format!("{portal}/subscriptions/{sub}/outages/{case}"),
            SUBSCRIBER,
            None,
        )
        .await;
        assert_eq!(view["booking_status"], "unavailable", "{view}");
        assert_eq!(view["approved_cents"], 2000);
        assert!(view["booked_cents"].is_null() && view["journal"].is_null());
        peer_server.abort();
        for server in servers {
            server.abort();
        }
    }
}

async fn recover_phone_receipt(c: &Ctx, case: Uuid, view: &str) -> (String, Value) {
    let transcription = json!({"channel":"phone","received_at":"2026-11-06T08:30:00+01:00","reference":"phone-123"});
    let phone_key = Uuid::new_v4();
    let manual = accepted(
        Method::PUT,
        &format!("{}/outage-cases/{case}/claims/{phone_key}", c.contractd_url),
        TOKEN,
        Some(&transcription),
    )
    .await;
    let phone_url = format!("{view}/claims/{phone_key}");
    let exact = accepted(Method::GET, &phone_url, SUBSCRIBER, None).await;
    assert_eq!(exact, manual["claim"]);
    assert_eq!(exact["channel"], "phone");
    let missing = format!("{view}/claims/{}", Uuid::new_v4());
    let unknown = request(Method::GET, &missing, SUBSCRIBER, None).await;
    assert_eq!(unknown.0, StatusCode::NOT_FOUND);
    assert_eq!(
        request(Method::GET, &phone_url, FOREIGN, None).await,
        unknown
    );
    (phone_url, exact)
}

#[tokio::test]
async fn subscriber_recovers_one_booked_outage_credit_after_a_lost_acknowledgement() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (account, sub) = fibre(&c).await;
    c.set_today(date!(2026 - 11 - 02)).await;
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM bills WHERE billing_account_id=$1")
        .bind(account)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let pdf = format!("/bills/{bill}/pdf");
    let (s, _, _, original) = c.bytes(&pdf).await;
    assert!(s.is_success() && original.starts_with(b"%PDF"));
    let before = accountingd::ledger::balance(&c.ledger, account)
        .await
        .unwrap();
    let case = Uuid::new_v4();
    observation(
        &c,
        sub,
        case,
        "reported",
        "2026-11-02",
        "2026-11-02T12:00:00+01:00",
    )
    .await;
    let (portal, servers) = portal(&c.billd_url, c.contractd_state.clone(), account).await;
    let view = format!("{portal}/subscriptions/{sub}/outages/{case}");
    let key = Uuid::new_v4();
    let claim = format!("{view}/claims/{key}");
    let empty = json!({});
    assert_eq!(
        request(Method::GET, &view, FOREIGN, None).await.0,
        StatusCode::NOT_FOUND
    );
    for _ in 0..2 {
        let receipt = accepted(Method::PUT, &claim, SUBSCRIBER, Some(&empty)).await;
        assert_eq!(receipt["claim"]["id"], json!(key));
        let lookup = format!("{}/outage-claims/{key}", c.contractd_url);
        let recovered = accepted(Method::GET, &lookup, TOKEN, None).await;
        assert_eq!(
            recovered,
            json!({"case_id": case, "claim": receipt["claim"]})
        );
    }
    c.set_today(date!(2026 - 11 - 08)).await;
    let (phone_url, exact) = recover_phone_receipt(&c, case, &view).await;
    observation(
        &c,
        sub,
        case,
        "fixed",
        "2026-11-08",
        "2026-11-08T00:00:00+01:00",
    )
    .await;
    approve_review(&c, case).await;
    let pending = accepted(Method::GET, &view, SUBSCRIBER, None).await;
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["approved_cents"], 2000);
    assert!(pending["journal"].is_null() && pending["booked_cents"].is_null());
    lost_acknowledgement(&c, account, before).await;
    let posted = accepted(Method::GET, &view, SUBSCRIBER, None).await;
    assert_eq!(posted["claim"]["id"], json!(key));
    assert_eq!(
        accepted(Method::GET, &phone_url, SUBSCRIBER, None).await,
        exact
    );
    assert_eq!(posted["state"], "posted");
    assert_eq!(posted["booked_cents"], 2000);
    let receipt = accepted(
        Method::GET,
        &format!("{}/outage-credits/{case}", c.accounting_url),
        "test-outage-receipt-token",
        None,
    )
    .await;
    assert_eq!(receipt["reference"], posted["journal"]);
    unavailable_booking(&c, account, sub, case, &receipt).await;
    let events: Vec<Value> = sqlx::query_scalar("SELECT data FROM events WHERE type=$1")
        .bind(telco_events::subscription::OUTAGE_CREDIT_APPROVED)
        .fetch_all(&c.contracts)
        .await
        .unwrap();
    assert_eq!(events, vec![json!({"id":sub,"case_id":case})]);
    assert_eq!(c.bytes(&pdf).await.3, original);
    for server in servers {
        server.abort();
    }
    c.finish().await;
}
