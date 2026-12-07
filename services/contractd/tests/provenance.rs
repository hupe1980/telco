//! Provenance: every event a command caused names its chain, its request and the key
//! that acted; a scheduled pass names none, even on the connection a command just used.

mod common;

use std::str::FromStr;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::auth::{Key, Keys, Role};
use telco_service::testing::CRM_TOKEN;
use time::macros::date;
use tower::ServiceExt;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

/// A request to `app` with a bearer token and an optional `Correlation-Id`; the answer
/// and the echoed `Correlation-Id`.
async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    token: &str,
    chain: Option<&[u8]>,
) -> (StatusCode, Value, Option<String>) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(chain) = chain {
        req = req.header(
            "Correlation-Id",
            header::HeaderValue::from_bytes(chain).unwrap(),
        );
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let echo = res
        .headers()
        .get("correlation-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        echo,
    )
}

async fn feed_after(c: &common::Ctx, after: usize) -> Vec<Value> {
    let (s, feed) = c.call("GET", "/events?limit=500", None).await;
    assert_eq!(s, StatusCode::OK, "{feed}");
    feed["events"].as_array().unwrap()[after..].to_vec()
}

fn is_v7(s: &Value) -> bool {
    s.as_str()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .is_some_and(|u| u.get_version_num() == 7)
}

fn handover() -> Value {
    json!({
        "order_reference": "ORD-2026-004711",
        "concluded_on": "2026-11-20",
        "customer": { "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
                      "city": "Kleinwalde", "consumer": true, "salutation": "sie" },
        "account": { "invoice_email": "erika@example.org", "payment_method": "direct-debit",
                     "mandate_reference": "MANDAT-0001", "mandate_signed_on": "2026-11-20",
                     "iban": "DE02120300000000202051" },
        "contract": { "start": "2026-12-01", "initial_months": 24, "notice_months": 1, "renews": true,
                      "summary_before_conclusion": false, "approved_on": "2026-11-20" },
        "subscriptions": [{ "product": "Glasfaser 1000", "plan": "example-fibre@2026-11/glasfaser-1000" }]
    })
}

#[tokio::test]
async fn a_signup_and_its_activation_share_one_chain() {
    let c = ctx!(date!(2026 - 11 - 20));
    let (s, taken, echo) = send(
        &c.app,
        "POST",
        "/signups",
        Some(handover()),
        CRM_TOKEN,
        Some(b"order-4711"),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{taken}");
    assert_eq!(echo.as_deref(), Some("order-4711"));
    let signup = feed_after(&c, 0).await;
    let subscription = taken["subscriptions"][0]["id"].as_str().unwrap();
    let (s, v, _) = send(
        &c.app,
        "POST",
        &format!("/subscriptions/{subscription}/activation"),
        Some(json!({ "on": "2026-12-01" })),
        common::TOKEN,
        Some(b"order-4711"),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let activation = feed_after(&c, signup.len()).await;
    let types: Vec<&str> = signup
        .iter()
        .chain(&activation)
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    for want in [
        "de.telco.contract.created",
        "de.telco.order.changed",
        "de.telco.product.changed",
        "de.telco.subscription.activated",
    ] {
        assert!(types.contains(&want), "{want} in {types:?}");
    }
    for e in signup.iter().chain(&activation) {
        assert_eq!(e["correlationid"], "order-4711", "{e}");
    }
    // One request, one cause: the signup's events share it, the activation has its own.
    let cause = &signup[0]["causationid"];
    assert!(is_v7(cause));
    assert!(signup.iter().all(|e| &e["causationid"] == cause));
    assert!(activation.iter().all(|e| e["causationid"] != *cause));
    // Who acted: the integration key for the signup, the operator's for the activation.
    assert!(
        signup
            .iter()
            .all(|e| e["authtype"] == "api_key" && e["authid"] == "crm")
    );
    assert!(
        activation
            .iter()
            .all(|e| e["authtype"] == "api_key" && e["authid"] == "operator")
    );
    c.finish().await;
}

#[tokio::test]
async fn an_invalid_correlation_id_starts_a_new_chain() {
    let c = ctx!(date!(2026 - 10 - 01));
    let long = "a".repeat(129);
    let mut seen = 0;
    for chain in [long.as_bytes(), b"tab\there".as_slice(), b"".as_slice()] {
        let (s, v, echo) = send(
            &c.app,
            "POST",
            "/customers",
            Some(
                json!({ "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
                         "city": "Musterstadt", "consumer": true, "salutation": "sie" }),
            ),
            common::TOKEN,
            Some(chain),
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let events = feed_after(&c, seen).await;
        seen += events.len();
        assert!(!events.is_empty());
        for e in &events {
            assert!(is_v7(&e["correlationid"]), "{e}");
            assert_eq!(e["correlationid"].as_str(), echo.as_deref());
        }
    }
    c.finish().await;
}

#[tokio::test]
async fn the_actor_is_the_keys_name() {
    let c = ctx!(date!(2026 - 10 - 01));
    let keys = Keys(Arc::new(vec![Key {
        name: "support".into(),
        role: Role::Operator,
        secret: "support-secret-0123456789".into(),
        scope: telco_service::filter::Scope::ALL,
    }]));
    let app = contractd::router(c.state.clone(), keys, None);
    let (s, v, _) = send(
        &app,
        "POST",
        "/customers",
        Some(
            json!({ "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
                     "city": "Musterstadt", "consumer": true, "salutation": "sie" }),
        ),
        "support-secret-0123456789",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let events = feed_after(&c, 0).await;
    assert!(!events.is_empty());
    for e in &events {
        assert_eq!(
            (&e["authtype"], &e["authid"]),
            (&json!("api_key"), &json!("support"))
        );
    }
    c.finish().await;
}

#[tokio::test]
async fn a_pass_on_the_commands_connection_carries_no_provenance() {
    let c = ctx!(date!(2026 - 10 - 01));
    // One connection: the pass below must reuse the command's.
    let pool = telco_service::db::connect_sized(
        sqlx::postgres::PgConnectOptions::from_str(&c.database().url("contractd_app")).unwrap(),
        "contractd",
        1,
    )
    .await
    .unwrap();
    let mut state = c.state.clone();
    state.pool = pool.clone();
    let app = contractd::router(state, telco_service::testing::keys(common::TOKEN), None);
    let (_, _, contract) = c.signup().await;
    let (s, v, _) = send(
        &app,
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
        common::TOKEN,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v, _) = send(
        &app,
        "POST",
        &format!("/contracts/{contract}/termination"),
        Some(json!({ "received_on": "2026-10-01" })),
        common::TOKEN,
        Some(b"command-chain"),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let before = feed_after(&c, 0).await;
    let last = before.last().unwrap();
    assert_eq!(last["correlationid"], "command-chain", "{last}");
    contractd::passes::run_all(&pool, date!(2029 - 01 - 01), 30)
        .await
        .unwrap();
    let passed = feed_after(&c, before.len()).await;
    assert!(!passed.is_empty(), "the pass emitted nothing");
    for e in &passed {
        for k in ["correlationid", "causationid", "authtype", "authid"] {
            assert!(e.get(k).is_none(), "{k} on a pass's event: {e}");
        }
    }
    pool.close().await;
    c.finish().await;
}
