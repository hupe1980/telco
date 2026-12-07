//! An opted-in fixed-line statement on PostgreSQL, including its legal deletion boundary.
use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
    routing::{get, post},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::{
    auth::{Key, Keys, Role},
    clock::TestClock,
    testing::{database, keys},
};
use time::macros::date;
use tower::ServiceExt;
use usaged::{
    App, Plan, SCHEMA,
    evn::{self, Candidate, Protection},
};
use uuid::Uuid;

async fn req(
    router: &Router,
    key: &str,
    method: &str,
    path: &str,
    data: Option<Value>,
) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {key}"));
    let body = data.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let request = request.header("content-type", "application/json");
    let res = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    (
        res.status(),
        res.into_body().collect().await.unwrap().to_bytes().to_vec(),
    )
}

fn customers(own: Uuid) -> Keys {
    let mut keys = keys("operator-key-123456");
    for (key, account) in [
        ("subscriber-key-1234", own),
        ("different-key-1234", Uuid::now_v7()),
    ] {
        Arc::make_mut(&mut keys.0).push(Key {
            name: key.into(),
            secret: key.into(),
            role: Role::Customer(account),
            scope: telco_service::filter::Scope::ALL,
        });
    }
    keys
}

async fn stage_calls(app: &App, sub: Uuid) {
    let mut tx = app.pool.begin().await.unwrap();
    evn::begin_capture(&mut tx).await.unwrap();
    let batch = Uuid::now_v7();
    for (row, meter, number, date) in [
        (1, "one", "+49301234567", "2026-12-04T18:09:10+01:00"),
        (2, "other", "+498001110111", "2026-12-04T18:09:10+01:00"),
        (3, "before", "+49301234567", "2026-11-30T18:09:10+01:00"),
        (4, "refused", "+49301234567", "2026-12-04T18:09:10+01:00"),
        (5, "bundled", "+49307777777", "2026-12-04T18:09:10+01:00"),
    ] {
        evn::stage(
            &mut tx,
            app,
            batch,
            row,
            Candidate {
                subscription: sub,
                meter,
                answered_at: date,
                seconds: 61,
                raw_destination: number,
            },
        )
        .await
        .unwrap();
    }
    evn::finish(&mut tx, batch, &[1, 2, 3, 5]).await.unwrap();
    tx.commit().await.unwrap();
}

fn protection(reviewed: &str, numbers: &str) -> Arc<Protection> {
    Arc::new(
        Protection::parse(&format!(
            "reviewed_on=\"{reviewed}\"\ndestinations=[{numbers}]"
        ))
        .unwrap(),
    )
}

async fn peer(
    bill: Uuid,
    sub: Uuid,
    account: Uuid,
) -> (Arc<Mutex<Value>>, String, tokio::task::JoinHandle<()>) {
    let data = Arc::new(Mutex::new(
        json!({"id":bill,"number":"R-0007","period":"2027-01-01","prices":"gross","account":account,"dispatched_on":"2027-01-31","records":[
        {"id":"one","subscription":sub,"billed_units":120,"amount":"0.38","lines":[2],"open_objection_on":null},
        {"id":"bundled","subscription":sub,"billed_units":0,"amount":"0.00","lines":[],"open_objection_on":null}]}),
    ));
    let lookup = data.clone();
    let read = data.clone();
    let peer = Router::new()
        .route(
            "/voice-invoice-facts/purge",
            post(|| async { Json(json!({"deleted":0})) }),
        )
        .route(
            "/voice-invoice-facts/{id}",
            get(move || async move { Json(read.lock().unwrap().clone()) }),
        )
        .route(
            "/voice-invoice-facts/lookup",
            post(move |Json(body): Json<Value>| async move {
                let mut invoice = lookup.lock().unwrap().clone();
                invoice["records"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|r| body["ids"].as_array().unwrap().contains(&r["id"]));
                let expired = if invoice["records"].as_array().unwrap().is_empty() {
                    body["ids"].clone()
                } else {
                    json!([])
                };
                Json(json!({"invoices":[invoice], "expired":expired}))
            }),
        );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(socket, peer).await.unwrap() });
    (data, url, task)
}

async fn elect(route: &Router, path: &str) {
    let election = json!({"mode":"shortened","declaration":"household_informed","evidence_ref":Uuid::now_v7()});
    assert_eq!(
        req(
            route,
            "operator-key-123456",
            "PUT",
            path,
            Some(json!({"mode":"full"}))
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        req(
            route,
            "subscriber-key-1234",
            "PUT",
            path,
            Some(election.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = req(route, "operator-key-123456", "PUT", path, Some(election)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["effective_on"],
        "2026-12-01"
    );
}

async fn assert_erased_after_replay(app: &App, sub: Uuid) {
    // An older billing sweep may already have reduced this record to an opaque
    // tombstone. The projection no longer contains a date or subscription.
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM evn_erased")
            .fetch_one(&app.pool)
            .await
            .unwrap(),
        2
    );
    let replay_batch = Uuid::now_v7();
    let mut tx = app.pool.begin().await.unwrap();
    evn::begin_capture(&mut tx).await.unwrap();
    evn::stage(
        &mut tx,
        app,
        replay_batch,
        1,
        Candidate {
            subscription: sub,
            meter: "one",
            answered_at: "2026-12-04T18:09:10+01:00",
            seconds: 61,
            raw_destination: "+49301234567",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM evn_calls")
            .fetch_one(&app.pool)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn consenting_customer_receives_only_permitted_sealed_lines_then_timely_disputes_control_deletion()
 {
    let Some(db) = database().await else {
        return;
    };
    let (_, pool) = db.service(&SCHEMA).await;
    let bill = Uuid::now_v7();
    let sub = Uuid::now_v7();
    let account = Uuid::now_v7();
    let (data, url, task) = peer(bill, sub, account).await;
    let mut app = App {
        source: telco_events::sources::USAGED.into(),
        pool,
        clock: Arc::new(TestClock::new(date!(2026 - 11 - 20))),
        client: reqwest::Client::new(),
        billd_url: url,
        token: "peer-key-123456789".into(),
        plan: Arc::new(Plan::parse("version='1'\n[prefixes]\n49='calls-landline'").unwrap()),
        protected: Some(protection("2026-10-01", "\"0800 111 0 111\"")),
    };
    let route = usaged::router(app.clone(), customers(account));
    let path = format!("/evn/preferences/{sub}");
    let read_path = format!("/evn/bills/{bill}");
    elect(&route, &path).await;
    app.clock.set(date!(2026 - 12 - 10));
    stage_calls(&app, sub).await;
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT destination FROM evn_calls ORDER BY meter")
            .fetch_all(&app.pool)
            .await
            .unwrap();
    assert_eq!(stored, ["+49307777xxx", "+49301234xxx"]);
    assert_eq!(
        req(&route, "different-key-1234", "GET", &read_path, None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = req(&route, "subscriber-key-1234", "GET", &read_path, None).await;
    assert_eq!(status, StatusCode::OK);
    let view: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(view["calls"].as_array().unwrap().len(), 1);
    assert_eq!(view["calls"][0]["amount"], "0.38");
    let (status, pdf) = req(
        &route,
        "subscriber-key-1234",
        "GET",
        &format!("{read_path}?format=pdf"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf.starts_with(b"%PDF-"));
    app.clock.set(date!(2027 - 08 - 01));
    data.lock().unwrap()["records"][0]["open_objection_on"] = json!("2027-07-31");
    assert_eq!(
        req(&route, "subscriber-key-1234", "GET", &read_path, None)
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    app.protected = Some(protection("2027-07-01", "\"+498001110111\""));
    let route = usaged::router(app.clone(), customers(account));
    assert_eq!(
        req(&route, "subscriber-key-1234", "GET", &read_path, None)
            .await
            .0,
        StatusCode::OK
    );
    let purge = || req(&route, "operator-key-123456", "POST", "/evn/purge", None);
    assert_eq!(
        serde_json::from_slice::<Value>(&purge().await.1).unwrap()["deleted"],
        1
    );
    data.lock().unwrap()["records"][0]["open_objection_on"] = Value::Null;
    assert_eq!(
        req(&route, "subscriber-key-1234", "GET", &read_path, None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    data.lock().unwrap()["records"] = json!([]);
    assert_eq!(
        serde_json::from_slice::<Value>(&purge().await.1).unwrap()["deleted"],
        1
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&purge().await.1).unwrap()["deleted"],
        0
    );
    task.abort();
    assert_erased_after_replay(&app, sub).await;
    db.drop().await;
}
