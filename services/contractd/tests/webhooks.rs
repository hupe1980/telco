//! Webhooks as an API: keys with roles and scopes, a webhook created, scoped, tested,
//! logged and replayed — and an integration key that sees only its own.

mod common;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use serde_json::{Value, json};
use telco_service::testing::{BI_TOKEN, CRM_REPLACEMENT_TOKEN, CRM_TOKEN};
use telco_service::webhook::{self, Secret};
use time::macros::date;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

/// Every delivery a receiver got: headers and body.
type Got = Arc<Mutex<Vec<(HeaderMap, Bytes)>>>;

/// A receiver that keeps every delivery's headers and body.
async fn receiver() -> (Got, String) {
    let got: Got = Arc::default();
    let app = Router::new()
        .route(
            "/hook",
            post(|State(g): State<Got>, h: HeaderMap, b: Bytes| async move {
                g.lock().unwrap().push((h, b));
                StatusCode::NO_CONTENT
            }),
        )
        .with_state(got.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (got, url)
}

/// The events a receiver got, each verified with `secret`.
fn verified(got: &Got, secret: &str) -> Vec<Value> {
    let secret = Secret::parse(secret).unwrap();
    got.lock()
        .unwrap()
        .iter()
        .map(|(h, b)| {
            let header =
                |n: &'static str| h.get(n).and_then(|v| v.to_str().ok()).map(str::to_owned);
            webhook::verify(
                std::slice::from_ref(&secret),
                header,
                b,
                webhook::now_unix(),
            )
            .expect("signed with the returned secret");
            serde_json::from_slice(b).unwrap()
        })
        .collect()
}

async fn drain(c: &common::Ctx) {
    telco_service::delivery::drain(&c.state.pool, &c.state.hub, true)
        .await
        .unwrap();
}

#[tokio::test]
async fn roles_refuse_what_they_may_not_do() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (s, p) = c
        .raw("POST", "/customers", Some("{}".into()), Some(BI_TOKEN))
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::FORBIDDEN, json!("auth.forbidden")),
        "{p}"
    );
    assert!(
        p["detail"].as_str().unwrap().contains("bi")
            && p["detail"].as_str().unwrap().contains("read")
    );
    let (s, _) = c
        .raw(
            "PUT",
            "/clock",
            Some(r#"{"today":"2026-10-02"}"#.into()),
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = c.raw("GET", "/customers?q=Mu", None, Some(BI_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "read reads");
    c.finish().await;
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one story, told in order: create, scope, test, log, replay"
)]
async fn a_webhook_is_scoped_tested_logged_and_replayed() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (crm_got, crm_url) = receiver().await;
    let (ops_got, ops_url) = receiver().await;
    // The integration key subscribes itself; the operator subscribes to everything.
    let body = |name: &str, url: &str| Some(json!({ "name": name, "url": url }).to_string());
    let (s, crm) = c
        .raw(
            "POST",
            "/webhooks",
            body("crm-hook", &crm_url),
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{crm}");
    let crm_secret = crm["secret"].as_str().unwrap().to_owned();
    assert!(crm_secret.starts_with("whsec_"));
    let (s, ops) = c
        .call(
            "POST",
            "/webhooks",
            Some(json!({ "name": "ops-hook", "url": ops_url })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{ops}");
    let ops_secret = ops["secret"].as_str().unwrap().to_owned();
    let (s, _) = c
        .raw(
            "POST",
            "/webhooks",
            body("crm-hook", &crm_url),
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "a name is taken once");

    c.signup().await; // customer, billing account and contract facts
    drain(&c).await;
    let types = |v: &[Value]| {
        v.iter()
            .map(|e| e["type"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let crm_types = types(&verified(&crm_got, &crm_secret));
    assert!(
        !crm_types.is_empty()
            && crm_types
                .iter()
                .all(|t| t.starts_with("de.telco.contract.")),
        "{crm_types:?}"
    );
    assert!(
        types(&verified(&ops_got, &ops_secret))
            .iter()
            .any(|t| t == "de.telco.customer.created")
    );
    // The feed obeys the same scope.
    let (_, feed) = c.raw("GET", "/events", None, Some(CRM_TOKEN)).await;
    assert!(feed["events"].as_array().unwrap().iter().all(|e| {
        e["type"]
            .as_str()
            .unwrap()
            .starts_with("de.telco.contract.")
    }));

    // Naming a subject selects within the scope and never widens it.
    let (_, all) = c.call("GET", "/events", None).await;
    let customer = all["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "de.telco.customer.created")
        .unwrap()["subject"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/events?subjects={customer}");
    let (_, operator) = c.call("GET", &path, None).await;
    assert!(!operator["events"].as_array().unwrap().is_empty());
    let (s, scoped) = c.raw("GET", &path, None, Some(CRM_TOKEN)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(scoped["events"], json!([]), "{scoped}");

    // An integration key sees and manages its own webhooks only; no list shows a secret.
    let (_, mine) = c
        .raw("GET", "/webhooks", None, Some(CRM_REPLACEMENT_TOKEN))
        .await;
    assert_eq!(
        mine.as_array()
            .unwrap()
            .iter()
            .map(|w| w["name"].clone())
            .collect::<Vec<_>>(),
        [json!("crm-hook")]
    );
    let (_, all) = c.call("GET", "/webhooks", None).await;
    for list in [&mine, &all] {
        let text = list.to_string();
        assert!(
            !text.contains(&crm_secret)
                && !text.contains(&ops_secret)
                && !text.contains("\"secret\""),
            "{text}"
        );
    }
    for path in ["/webhooks/ops-hook", "/webhooks/ops-hook/deliveries"] {
        assert_eq!(
            c.raw("GET", path, None, Some(CRM_TOKEN)).await.0,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    assert_eq!(
        c.raw("POST", "/webhooks/ops-hook/test", None, Some(CRM_TOKEN))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (_, all) = c.call("GET", "/webhooks", None).await;
    assert!(!all.to_string().contains("whsec_"), "{all}");
    assert_eq!(all.as_array().unwrap().len(), 2);

    // The test delivery: a signed ping, answered with the endpoint's status.
    let before = crm_got.lock().unwrap().len();
    let (s, t) = c
        .raw("POST", "/webhooks/crm-hook/test", None, Some(CRM_TOKEN))
        .await;
    assert_eq!(
        (s, t["delivered"].clone(), t["status"].clone()),
        (StatusCode::OK, json!(true), json!(204)),
        "{t}"
    );
    let pings = verified(&crm_got, &crm_secret);
    assert_eq!(pings.len(), before + 1);
    assert_eq!(pings.last().unwrap()["type"], "de.telco.test.ping");
    assert_eq!(
        pings.last().unwrap()["data"],
        json!({ "webhook": "crm-hook" })
    );

    // The log has every attempt; replay from the beginning delivers the range again.
    let (_, log) = c
        .raw(
            "GET",
            "/webhooks/crm-hook/deliveries",
            None,
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(log.as_array().unwrap().len(), crm_types.len() + 1, "{log}");
    assert_eq!(log[0]["type"], "de.telco.test.ping");
    let (s, _) = c
        .raw(
            "POST",
            "/webhooks/crm-hook/replay",
            Some(r#"{"after":0}"#.into()),
            Some(CRM_TOKEN),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    drain(&c).await;
    assert_eq!(
        verified(&crm_got, &crm_secret).len(),
        before + 1 + crm_types.len(),
        "replayed in full"
    );

    assert_eq!(
        c.raw("DELETE", "/webhooks/crm-hook", None, Some(CRM_TOKEN))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    c.finish().await;
}
