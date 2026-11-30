//! `Idempotency-Key`: a retried POST gets the first answer, never a second customer; the
//! key is the caller's own, and bound to the request it was first used for.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::testing::{CRM_REPLACEMENT_TOKEN, CRM_TOKEN};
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

async fn post(
    c: &common::Ctx,
    token: &str,
    key: &str,
    body: &Value,
) -> (StatusCode, Option<String>, Value) {
    let req = Request::builder()
        .method("POST")
        .uri("/customers")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("idempotency-key", key)
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = c.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let replayed = res
        .headers()
        .get("idempotent-replayed")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        replayed,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn customers(c: &common::Ctx) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM customers")
        .fetch_one(&c.owner)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_retried_post_is_answered_once() {
    let c = ctx!(date!(2026 - 10 - 01));
    let erika = json!({ "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
        "city": "Musterstadt", "consumer": true, "salutation": "sie" });

    let (s1, r1, first) = post(&c, common::TOKEN, "signup-42", &erika).await;
    assert_eq!((s1, r1), (StatusCode::CREATED, None), "{first}");
    let (s2, r2, again) = post(&c, common::TOKEN, "signup-42", &erika).await;
    assert_eq!(
        (s2, r2.as_deref()),
        (StatusCode::CREATED, Some("true")),
        "the first answer, again"
    );
    assert_eq!(first["id"], again["id"]);
    assert_eq!(customers(&c).await, 1, "one customer, not two");

    // The same key for another request is refused.
    let mut max = erika.clone();
    max["name"] = json!("Max Mustermann");
    let (s, _, p) = post(&c, common::TOKEN, "signup-42", &max).await;
    assert_eq!(
        (s, p["code"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("idempotency.mismatch")
        ),
        "{p}"
    );

    // Another caller's key of the same name is another key.
    let (s, r, other) = post(&c, CRM_TOKEN, "signup-42", &erika).await;
    assert_eq!((s, r), (StatusCode::CREATED, None), "{other}");
    assert_ne!(other["id"], first["id"]);
    let (status, replayed, rotated) = post(&c, CRM_REPLACEMENT_TOKEN, "signup-42", &erika).await;
    assert_eq!(
        (status, replayed.as_deref()),
        (StatusCode::CREATED, Some("true"))
    );
    assert_eq!(rotated, other);

    // A refused request is kept too: its retry is refused the same way, nothing created.
    let bad = json!({ "name": "" });
    let (s, _, _) = post(&c, common::TOKEN, "bad-1", &bad).await;
    let (s2, r2, _) = post(&c, common::TOKEN, "bad-1", &bad).await;
    assert_eq!((s, s2, r2.as_deref()), (s, s, Some("true")));
    assert!(s.is_client_error());

    let (s, _, p) = post(&c, common::TOKEN, &"x".repeat(256), &erika).await;
    assert_eq!(p["code"], json!("idempotency.invalid"), "{s}");
    assert_eq!(customers(&c).await, 2);
    c.finish().await;
}
