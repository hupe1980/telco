//! The example service (`examples/notice.rs`): it refuses to start without a key or a
//! subscriber secret, and a published notice reaches the feed and the subscriber,
//! signed, with ids and dates only.

#[allow(dead_code)]
#[path = "../examples/notice.rs"]
mod notice;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use telco_service::clock::TestClock;
use telco_service::webhook::{self, Secret};
use tower::ServiceExt;

const KEY: &str = "notice-key-0123456789";
const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";

#[test]
fn it_refuses_to_start_without_a_key_or_a_secret() {
    let gaps = notice::config(&BTreeMap::new()).err().unwrap();
    for var in [
        "NOTICE_DATABASE_URL",
        "NOTICE_API_KEY",
        "NOTICE_SUBSCRIBER_URL",
        "NOTICE_SUBSCRIBER_SECRET",
    ] {
        assert!(gaps.iter().any(|g| g.contains(var)), "{var}: {gaps:?}");
    }
    let vars: BTreeMap<String, String> = [
        ("NOTICE_DATABASE_URL", "postgres://x"),
        ("NOTICE_API_KEY", KEY),
        ("NOTICE_SUBSCRIBER_URL", "https://crm.example/hooks"),
        ("NOTICE_SUBSCRIBER_SECRET", SECRET),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let cfg = notice::config(&vars).unwrap_or_else(|gaps| panic!("{gaps:?}"));
    assert!(cfg.listen.ip().is_loopback(), "{}", cfg.listen);
}

#[tokio::test]
async fn a_notice_reaches_the_feed_and_the_subscriber_signed() {
    let Some(db) = telco_service::testing::database().await else {
        return;
    };
    let (_owner, pool) = db.service(&notice::SCHEMA).await;
    // The subscriber: verifies each delivery and keeps its body.
    let got: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
    let sink = got.clone();
    let receiver = axum::Router::new().fallback(axum::routing::post(
        move |headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
            let header = |h: &'static str| {
                headers
                    .get(h)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let secrets = [Secret::parse(SECRET).unwrap()];
            if webhook::verify(&secrets, header, &body, webhook::now_unix()).is_err() {
                return StatusCode::UNAUTHORIZED;
            }
            sink.lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            StatusCode::NO_CONTENT
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, receiver).await });

    let keys = telco_service::auth::Keys::operator(KEY);
    let clock = Arc::new(TestClock::new(time::macros::date!(2026 - 12 - 07)));
    let app = notice::router(pool.clone(), clock, keys.clone());
    let call = |method: &str, path: &str, body: &str| {
        Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {KEY}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let res = app
        .clone()
        .oneshot(call(
            "POST",
            "/notices",
            r#"{"title":"Wartung Netz Nord","starts_on":"2026-12-10"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = app
        .clone()
        .oneshot(call(
            "POST",
            "/notices",
            r#"{"title":"","starts_on":"2026-12-10"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let res = app.oneshot(call("GET", "/events", "")).await.unwrap();
    let page: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let event = &page["events"][0];
    assert_eq!(event["type"], notice::PUBLISHED.name);
    assert_eq!(event["dataschema"], notice::PUBLISHED.dataschema);
    assert_eq!(event["businessdate"], "2026-12-07");
    assert_eq!(
        (&event["authtype"], &event["authid"]),
        (&"api_key".into(), &"operator".into())
    );
    assert!(event["data"].get("title").is_none(), "ids and dates only");

    let subscriber = telco_service::delivery::Subscriber::configured(
        "subscriber".into(),
        url,
        Secret::parse(SECRET).unwrap(),
        telco_service::filter::Filters::default(),
    );
    let hub =
        telco_service::webhooks::Hub::new("urn:example:notice", vec![subscriber], None, keys, true);
    let drained = telco_service::delivery::drain(&pool, &hub, true)
        .await
        .unwrap();
    assert_eq!(drained.delivered, 1);
    assert_eq!(got.lock().unwrap()[0]["id"], event["id"]);
    db.drop().await;
}
