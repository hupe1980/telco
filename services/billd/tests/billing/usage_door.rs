//! A call passes through both service owners, real tariff rating, a dispute and physical deletion.
use super::{BOOK, bills, common, fibre};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use telco_service::{
    auth::{Key, Role},
    clock::Clock,
    testing::keys,
};
use time::macros::date;
use tower::ServiceExt;
use uuid::Uuid;

async fn json_call(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> Value {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert!(status.is_success(), "{method} {path}: {status} {value}");
    value
}

async fn import(app: &Router, sub: &str, id: Uuid) -> Value {
    let csv = format!(
        "subscription,call_id,destination,answered_at,seconds\n{sub},call-once,01511234567,2026-11-12T10:20:00+01:00,61\n{sub},included-once,0301234567,2026-11-12T11:20:00+01:00,40\n"
    );
    let req = Request::put(format!("/voice-batches/{id}"))
        .header("content-type", "text/csv")
        .header("authorization", "Bearer east-switch-test-token")
        .body(Body::from(csv))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::OK, "{v}");
    v
}

async fn dispute(c: &common::Ctx, bill: &str, line: &Value, account: &str) -> Uuid {
    let mut keys = keys(common::TOKEN);
    Arc::make_mut(&mut keys.0).push(Key {
        name: "customer".into(),
        role: Role::Customer(account.parse().unwrap()),
        secret: "customer-secret-key".into(),
        scope: telco_service::filter::Scope::ALL,
    });
    let app = billd::router(c.billd_state.clone(), keys, None);
    let id = Uuid::now_v7();
    let receipt = json_call(
        &app,
        "PUT",
        &format!("/selfcare/bills/{bill}/objections/{id}"),
        "customer-secret-key",
        Some(json!({"line":line,"reason":"Bitte prüfen Sie den Preis."})),
    )
    .await;
    assert_eq!(receipt["status"], "received");
    assert_eq!(
        c.call(
            "PUT",
            &format!("/billing-objections/{id}/decision"),
            Some(json!({"answer":"Ihre Prüfung läuft."}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    id
}

async fn verify_replay(c: &common::Ctx, bill: &str) {
    let (status, value) = c.call("GET", &format!("/bill-replays/{bill}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let replay: telco_core::replay::BillReplay = serde_json::from_value(value).unwrap();
    replay
        .verify(&|reference| c.billd_state.books.get(reference))
        .unwrap();
}
async fn verify_erasure(c: &common::Ctx, bill: &str, usage: &Router) {
    // The billing sweep can finish even when the presentation service is offline.
    assert_eq!(
        billd::purge_voice_evidence(&c.billd_state).await.unwrap(),
        2
    );
    let gone = c.call("GET", &format!("/bill-replays/{bill}"), None).await;
    assert_eq!(gone.0, StatusCode::GONE);
    assert_eq!(gone.1["code"], "bill.replay-expired");
    let deleted:(i64,i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM usage WHERE usage_id LIKE 'voice:%'),
        (SELECT count(*) FROM voice_replays),(SELECT count(*) FROM voice_line_shares),(SELECT count(*) FROM voice_dedup)")
        .fetch_one(&c.pool).await.unwrap();
    assert_eq!(deleted, (0, 0, 0, 2));
    let original = c.call("GET", &format!("/bills/{bill}"), None).await;
    assert_eq!(original.0, StatusCode::OK);
    assert!(
        super::lines(&original.1).contains(&super::s("Anrufe in Mobilfunknetze (2 Min.)", "0.38"))
    );
    assert_eq!(
        json_call(usage, "POST", "/evn/purge", common::TOKEN, None).await["deleted"],
        2
    );
}

#[tokio::test]
async fn a_real_switch_call_reaches_the_invoice_and_statement_then_expires_after_final_resolution()
{
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (account, _, sub) = fibre(&c, "2026-10-05", BOOK).await;
    let (owner, pool) = c.database().service(&usaged::SCHEMA).await;
    let state = usaged::App {
        source: telco_events::sources::USAGED.into(),
        pool: pool.clone(),
        clock: c.clock.clone(),
        client: reqwest::Client::new(),
        billd_url: c.billd_url.clone(),
        token: "test-mediation-service-token".into(),
        plan: Arc::new(
            usaged::Plan::parse(include_str!("../../../../samples/voice/numbering.toml")).unwrap(),
        ),
        protected: Some(Arc::new(
            usaged::evn::Protection::parse(
                "reviewed_on='2026-10-01'\ndestinations=['08001110111']",
            )
            .unwrap(),
        )),
    };
    let mut keys = keys(common::TOKEN);
    Arc::make_mut(&mut keys.0).push(Key {
        name: "reader".into(),
        role: Role::Customer(account.parse().unwrap()),
        secret: "customer-secret-key".into(),
        scope: telco_service::filter::Scope::ALL,
    });
    let app = usaged::router(state.clone(), keys.clone());
    json_call(&app,"PUT",&format!("/evn/preferences/{sub}"),common::TOKEN,Some(json!({"mode":"shortened","include_bundled":true,"declaration":"household_informed","evidence_ref":Uuid::now_v7()}))).await;
    c.set_today(date!(2026 - 11 - 12)).await;
    let id = Uuid::now_v7();
    let receipt = import(&app, &sub, id).await;
    assert_eq!(receipt["counts"]["accepted"], 2, "{receipt}");
    c.set_today(date!(2026 - 12 - 01)).await;
    let invoices = bills(&c, &account).await;
    let bill = invoices.last().unwrap()["id"].as_str().unwrap();
    verify_replay(&c, bill).await;
    let statement = json_call(
        &app,
        "GET",
        &format!("/evn/bills/{bill}"),
        "customer-secret-key",
        None,
    )
    .await;
    let flat = &statement["calls"][1];
    assert_eq!(flat["destination"], "+49301234xxx");
    assert_eq!(flat["billed_units"], 0);
    assert_eq!(flat["amount"], "0.00");
    assert_eq!(flat["lines"], json!([]));
    let row = &statement["calls"][0];
    assert_eq!(row["destination"], "+491511234xxx");
    assert_eq!(row["amount"], "0.38");
    assert_eq!(row["billed_units"], 120);
    let sent = c
        .call(
            "PUT",
            &format!("/invoice-dispatches/{bill}"),
            Some(json!({"reference":"send-42","dispatched_on":"2026-12-01"})),
        )
        .await;
    assert_eq!(sent.0, StatusCode::NO_CONTENT);
    let objection = dispute(&c, bill, &row["lines"][0], &account).await;
    c.clock.set(date!(2027 - 06 - 02));
    let mut state = state;
    state.protected = Some(Arc::new(
        usaged::evn::Protection::parse("reviewed_on='2027-06-01'\ndestinations=['08001110111']")
            .unwrap(),
    ));
    let app = usaged::router(state, keys);
    assert_eq!(
        json_call(&app, "POST", "/evn/purge", common::TOKEN, None).await["deleted"],
        0
    );
    assert_eq!(
        c.call(
            "PUT",
            &format!("/billing-objections/{objection}/resolution"),
            Some(json!({"reference":"customer-withdrawal-54"}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    verify_erasure(&c, bill, &app).await;
    assert_eq!(import(&app, &sub, id).await, receipt);
    assert_eq!(
        import(&app, &sub, Uuid::now_v7()).await["counts"]["duplicate"],
        2
    );
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM evn_calls")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
    owner.close().await;
    pool.close().await;
    c.finish().await;
}
