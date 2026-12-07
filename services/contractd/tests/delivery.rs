//! Delivery: in order, signed, at least once, nothing skipped; a cursor that waits for a
//! 2xx; back-off, a 410 that pauses, a type filter that still advances; no secret in any
//! trace; one sender per subscriber.

mod common;

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use serde_json::{Value, json};
use telco_service::delivery::{self, Subscriber};
use telco_service::webhook::{self, Secret};
use time::macros::date;

const SECRET: &str = "delivery-test-secret-0123456789abcdef";

#[derive(Clone)]
struct Receiver {
    status: Arc<AtomicU16>,
    got: Arc<Mutex<Vec<Value>>>,
}

async fn receive(State(r): State<Receiver>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let header = |h: &'static str| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let verified = webhook::verify(
        &[Secret::parse(SECRET).unwrap()],
        header,
        &body,
        webhook::now_unix(),
    );
    assert!(verified.is_ok(), "an unsigned delivery: {verified:?}");
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/cloudevents+json")
    );
    let status = StatusCode::from_u16(r.status.load(Ordering::SeqCst)).unwrap();
    if status.is_success() {
        r.got
            .lock()
            .unwrap()
            .push(serde_json::from_slice(&body).unwrap());
    }
    status
}

async fn receiver() -> (Receiver, String) {
    let r = Receiver {
        status: Arc::new(AtomicU16::new(200)),
        got: Arc::new(Mutex::new(Vec::new())),
    };
    let app = Router::new()
        .route("/inbox", post(receive))
        .with_state(r.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/inbox", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (r, url)
}

/// A configured subscriber; each of `prefixes` is a `prefix` filter on `type`, any of
/// them matching.
fn subscriber(name: &str, url: &str, prefixes: &[&str]) -> Subscriber {
    let filters = if prefixes.is_empty() {
        String::from("[]")
    } else {
        let any: Vec<String> = prefixes
            .iter()
            .map(|p| format!(r#"{{"prefix":{{"type":"{p}"}}}}"#))
            .collect();
        format!(r#"[{{"any":[{}]}}]"#, any.join(","))
    };
    Subscriber::configured(
        name.into(),
        url.into(),
        Secret::parse(SECRET).unwrap(),
        telco_service::filter::parse(&filters).unwrap(),
    )
}

macro_rules! ctx {
    ($d:expr, $subs:expr) => {
        match common::with_subscribers($d, $subs).await {
            Some(c) => c,
            None => return,
        }
    };
}

async fn drain(c: &common::Ctx) -> delivery::Drained {
    drain_as(c, true).await
}

/// `force` is the test clock's drain; without it, the scheduled worker's.
async fn drain_as(c: &common::Ctx, force: bool) -> delivery::Drained {
    let s = &c.state;
    delivery::drain(&s.pool, &s.hub, force).await.unwrap()
}

#[tokio::test]
async fn unreadable_delivery_status_degrades_an_otherwise_healthy_service() {
    let c = ctx!(date!(2026 - 10 - 01), vec![]);
    sqlx::query("ALTER TABLE deliveries RENAME TO unavailable_deliveries")
        .execute(&c.owner)
        .await
        .unwrap();
    let (_, health) = c.call("GET", "/status", None).await;
    assert_eq!(health["database"], "ok");
    assert_eq!(health["status"], "degraded");
    c.finish().await;
}

#[tokio::test]
async fn a_failing_subscriber_keeps_its_place_and_gets_everything_in_order_later() {
    let (r, url) = receiver().await;
    let c = ctx!(date!(2026 - 10 - 01), vec![subscriber("billd", &url, &[])]);
    r.status.store(503, Ordering::SeqCst);
    c.signup().await; // customer, account, contract and the contract's product-lifecycle@1
    let d = drain(&c).await;
    assert_eq!(
        (d.delivered, d.behind.clone()),
        (0, vec!["billd".to_owned()])
    );
    let (_, health) = c.call("GET", "/status", None).await;
    assert_eq!(health["status"], "behind", "{health}");
    let sub = &health["subscribers"][0];
    assert_eq!(
        (sub["pending"].clone(), sub["last_error"].clone()),
        (json!(4), json!("status 503"))
    );
    assert!(!health.to_string().contains(SECRET));
    // It recovers: everything arrives, in feed order, and the cursor reaches the end.
    r.status.store(200, Ordering::SeqCst);
    let d = drain(&c).await;
    assert_eq!((d.delivered, d.behind.len()), (4, 0));
    let got = r.got.lock().unwrap().clone();
    let types: Vec<&str> = got.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "de.telco.customer.created",
            "de.telco.billing-account.created",
            "de.telco.contract.created",
            "de.telco.product.changed"
        ]
    );
    let ids: Vec<&str> = got.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
    assert!(got.iter().all(|e| e["source"] == "urn:telco:contractd"));
    let (_, health) = c.call("GET", "/status", None).await;
    assert_eq!(health["status"], "ok", "{health}");
    // Nothing is sent twice once taken.
    assert_eq!(drain(&c).await.delivered, 0);
    c.finish().await;
}

#[tokio::test]
async fn gone_pauses_a_filter_still_advances_and_one_sender_at_a_time() {
    let (r, url) = receiver().await;
    let (gone, gone_url) = receiver().await;
    gone.status.store(410, Ordering::SeqCst);
    let c = ctx!(
        date!(2026 - 10 - 01),
        vec![
            subscriber("contracts-only", &url, &["de.telco.contract."]),
            subscriber("old-crm", &gone_url, &[]),
        ]
    );
    c.signup().await;
    let d = drain(&c).await;
    assert_eq!(d.behind, ["old-crm"]);
    // The filter delivered only the contract and still moved past the rest.
    let got: Vec<String> = r
        .got
        .lock()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(got, ["de.telco.contract.created"]);
    let (_, health) = c.call("GET", "/status", None).await;
    let subs = health["subscribers"].as_array().unwrap();
    let only = subs
        .iter()
        .find(|s| s["subscriber"] == "contracts-only")
        .unwrap();
    let old = subs.iter().find(|s| s["subscriber"] == "old-crm").unwrap();
    assert_eq!(only["pending"], 0);
    assert_eq!(
        (old["paused"].clone(), old["last_error"].clone()),
        (json!(true), json!("status 410"))
    );
    // A paused subscriber is not tried again, even when it would answer.
    gone.status.store(200, Ordering::SeqCst);
    drain(&c).await;
    assert!(gone.got.lock().unwrap().is_empty());
    // While another instance holds a subscriber's lock, this one sends nothing to it.
    let mut held = c.pool.acquire().await.unwrap();
    let locked: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext('delivery:' || $1))")
            .bind("contracts-only")
            .fetch_one(&mut *held)
            .await
            .unwrap();
    assert!(locked);
    c.call("POST", "/customers", Some(json!({ "name": "B", "street": "S", "postcode": "1", "city": "C", "consumer": true, "salutation": "du" }))).await;
    let k = c.signup().await.2;
    let _ = k;
    let before = r.got.lock().unwrap().len();
    let d = drain_as(&c, false).await;
    assert!(d.behind.contains(&"contracts-only".to_owned()));
    assert_eq!(
        r.got.lock().unwrap().len(),
        before,
        "a locked subscriber received a delivery"
    );
    // The test clock's drain waits for the sender instead: released while it waits, the
    // second contract arrives before the drain answers.
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(r.got.lock().unwrap().len(), before, "sent while locked");
        sqlx::query("SELECT pg_advisory_unlock(hashtext('delivery:' || $1))")
            .bind("contracts-only")
            .execute(&mut *held)
            .await
            .unwrap();
    };
    let (d, ()) = tokio::join!(drain(&c), release);
    drop(held);
    assert!(
        !d.behind.contains(&"contracts-only".to_owned()),
        "{:?}",
        d.behind
    );
    assert_eq!(
        r.got.lock().unwrap().len(),
        before + 1,
        "the second contract arrives after the lock"
    );
    c.finish().await;
}

#[tokio::test]
async fn setting_the_clock_delivers_before_it_answers() {
    let (r, url) = receiver().await;
    let c = ctx!(date!(2026 - 10 - 01), vec![subscriber("billd", &url, &[])]);
    c.signup().await;
    assert!(
        r.got.lock().unwrap().is_empty(),
        "nothing is sent until a drain"
    );
    let v = c.set_today(date!(2026 - 10 - 02)).await;
    assert_eq!(
        (v["delivered"].clone(), v["behind"].clone()),
        (json!(4), json!([]))
    );
    assert_eq!(r.got.lock().unwrap().len(), 4);
    r.status.store(500, Ordering::SeqCst);
    c.signup().await;
    let v = c.set_today(date!(2026 - 10 - 03)).await;
    assert_eq!(
        v["behind"],
        json!(["billd"]),
        "the answer says who is behind"
    );
    c.finish().await;
}
