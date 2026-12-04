//! The unchanged upstream response survives an interrupted local acknowledgement.
use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::put,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::{
    auth::{Role, forbidden},
    clock::TestClock,
    testing,
};
use tower::ServiceExt;
use usaged::{App, Plan};
use uuid::Uuid;

#[derive(Clone, Default)]
struct Peer(Arc<Mutex<Vec<Value>>>, usize);
async fn owner(State(peer): State<Peer>, headers: HeaderMap, Json(input): Json<Value>) -> Response {
    assert_eq!(
        headers["authorization"],
        "Bearer test-mediation-service-token"
    );
    let mut requests = peer.0.lock().unwrap();
    requests.push(input.clone());
    if requests.len() <= peer.1 {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    assert_eq!(requests[0], input);
    let rows=input["rows"].as_array().unwrap().iter().map(|r| {
        json!({"row":r["row"],"status":"accepted","reason":"never expose upstream raw content"})
    }).collect::<Vec<_>>();
    Json(json!({"rows":rows})).into_response()
}
async fn peer(outages: usize) -> (String, Peer) {
    let peer = Peer(Arc::default(), outages);
    let service = Router::new()
        .route("/classified-voice-batches/{id}", put(owner))
        .with_state(peer.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    (origin, peer)
}
async fn call(
    service: &Router,
    method: &str,
    path: &str,
    token: &str,
    payload: &str,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "text/csv")
        .body(Body::from(payload.to_owned()))
        .unwrap();
    let result = service.clone().oneshot(req).await.unwrap();
    let status = result.status();
    let bytes = result.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}
const EAST: &str = "east-switch-test-token";
const WEST: &str = "west-switch-test-token";
const CSV: &str = "subscription,call_id,destination,answered_at,seconds\n00000000-0000-0000-0000-000000000001,raw-call-id,+491511234567,2026-11-01T00:05:00+01:00,61\nbad,row\n";
async fn service(pool: &sqlx::PgPool, outages: usize) -> (App, Peer) {
    let (billd_url, peer) = peer(outages).await;
    let plan = Plan::parse("version='v1'\n[prefixes]\n'49'='calls-mobile'").unwrap();
    let state = App {
        source: telco_events::sources::USAGED.into(),
        pool: pool.clone(),
        clock: Arc::new(TestClock::new(time::macros::date!(2026 - 11 - 03))),
        client: reqwest::Client::new(),
        billd_url,
        token: "test-mediation-service-token".into(),
        plan: Arc::new(plan),
        protected: None,
    };
    (state, peer)
}
#[tokio::test]
async fn frozen_handoff_recovers_without_raw_data_or_reclassification() {
    let Some(db) = testing::database().await else {
        return;
    };
    let (_, pool) = db.service(&usaged::SCHEMA).await;
    let (mut state, peer) = service(&pool, 1).await;
    let estate = usaged::router(state.clone(), testing::keys("operator-test-token"));
    let id = Uuid::now_v7();
    let path = format!("/voice-batches/{id}");
    assert_eq!(
        call(&estate, "PUT", &path, "operator-test-token", CSV)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&estate, "PUT", &path, EAST, CSV).await.1["code"],
        "voice.delivery-pending"
    );
    assert_eq!(
        call(&estate, "GET", &path, WEST, "").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&estate, "GET", &path, EAST, "").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        call(&estate, "PUT", &path, WEST, CSV).await.0,
        StatusCode::CONFLICT
    );
    let pending: String =
        sqlx::query_scalar("SELECT classified::text FROM voice_pending WHERE batch=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    for private in ["+491511234567", "raw-call-id"] {
        assert!(!pending.contains(private));
    }
    state.plan = Arc::new(Plan::parse("version='v2'\n[prefixes]\n'49'='calls-landline'").unwrap());
    usaged::retry_one(&state).await.unwrap();
    let receipt = call(&estate, "GET", &path, EAST, "").await.1;
    assert_eq!(receipt["plan"], "v1");
    assert_eq!(receipt["counts"], json!({"accepted":1,"rejected":1}));
    assert_eq!(receipt["rows"][0]["row"], 1);
    assert!(!receipt.to_string().contains("upstream raw"));
    assert_eq!(call(&estate, "PUT", &path, EAST, CSV).await.1, receipt);
    assert_eq!(
        call(&estate, "PUT", &path, EAST, &CSV.replace(",61", ",62"))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&estate, "GET", "/voice-batches", WEST, "").await.1,
        json!([])
    );
    assert_eq!(peer.0.lock().unwrap().len(), 2);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM voice_pending")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    check_feed(&estate, id).await;
    testing::assert_events_are_typed(&pool).await;
    db.drop().await;
}
#[tokio::test]
async fn a_failing_job_waits_behind_other_batches_on_the_next_worker_pass() {
    let Some(db) = testing::database().await else {
        return;
    };
    let (_, pool) = db.service(&usaged::SCHEMA).await;
    let (app, _peer) = service(&pool, 3).await;
    let estate = usaged::router(app.clone(), testing::keys("operator-test-token"));
    let first = format!("/voice-batches/{}", Uuid::now_v7());
    let second = format!("/voice-batches/{}", Uuid::now_v7());
    for batch in [&first, &second] {
        assert_eq!(
            call(&estate, "PUT", batch, EAST, CSV).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    assert!(usaged::retry_one(&app).await.is_err());
    usaged::retry_one(&app).await.unwrap();
    assert_eq!(
        call(&estate, "GET", &second, EAST, "").await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&estate, "GET", &first, EAST, "").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    usaged::retry_one(&app).await.unwrap();
    assert_eq!(
        call(&estate, "GET", &first, EAST, "").await.0,
        StatusCode::OK
    );
    db.drop().await;
}
async fn check_feed(service: &Router, id: Uuid) {
    assert_eq!(
        call(service, "GET", "/usage/events", EAST, "").await.0,
        StatusCode::FORBIDDEN
    );
    let feed = call(service, "GET", "/usage/events", "operator-test-token", "")
        .await
        .1;
    let events = feed["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["source"], telco_events::sources::USAGED);
    assert_eq!(events[0]["type"], telco_events::usage::BATCH_RECONCILED);
    assert_eq!(events[0]["data"], json!({"id":id}));
    let next = format!("/usage/events?after={}", feed["next"]);
    assert_eq!(
        call(service, "GET", &next, "operator-test-token", "")
            .await
            .1["events"],
        json!([])
    );
}
#[test]
fn the_contract_and_role_table_match_the_customer_and_switch_boundary() {
    let mut method_paths = Vec::new();
    let mut path = "";
    for line in usaged::OPENAPI.lines() {
        if line.starts_with("  /") {
            path = line.trim().trim_end_matches(':');
        }
        if let Some(method) = line.strip_prefix("    ").and_then(|s| s.strip_suffix(':'))
            && matches!(method, "get" | "put" | "post" | "delete" | "patch")
        {
            method_paths.push((method.to_uppercase(), path.to_string()));
        }
    }
    let mut routes = usaged::ROUTES
        .iter()
        .map(|(m, r)| (m.to_string(), r.to_string()))
        .collect::<Vec<_>>();
    method_paths.sort();
    routes.sort();
    assert_eq!(method_paths, routes);
    let principal = Role::Customer(Uuid::nil());
    for (m, p) in usaged::ROUTES
        .iter()
        .filter(|(_, p)| p.starts_with("/voice") || p.starts_with("/evn"))
    {
        let method = m.parse().unwrap();
        assert_eq!(
            !forbidden(Role::Switch, &method, p),
            p.starts_with("/voice")
        );
        assert_eq!(!forbidden(principal, &method, p), *p == "/evn/bills/{id}");
        assert!(forbidden(Role::Mediation, &method, p));
    }
}
