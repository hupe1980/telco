//! Customer evidence from a quiet day through warning delivery and month-end.
mod common;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use telco_service::auth::{Key, Keys, Role};
use time::macros::date;
use tower::ServiceExt;
use uuid::Uuid;

async fn setup(c: &common::Ctx) -> (String, String) {
    let (_, account, contract) = c.signup().await;
    let (s, v) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({"approved_on":"2026-10-01"})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s,v)=c.call("POST",&format!("/contracts/{contract}/subscriptions"),Some(json!({"product":"Mobilfunk","plan":"smart-25","book_version":"example-mobile@2026-11"}))).await;
    assert_eq!(s, 201, "{v}");
    let sub = v["id"].as_str().unwrap().to_owned();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sub}/activation"),
            Some(json!({"on":"2026-11-01"})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    (account, sub)
}

async fn add(c: &common::Ctx, sub: &str, reference: &str, day: &str, kind: &str, quantity: u64) {
    let (s,v)=c.call("POST","/usage",Some(json!({"records":[{"subscription":sub,"id":reference,"date":day,"kind":kind,"quantity":quantity}]}))).await;
    assert_eq!(s, 200, "{v}");
}

async fn queue(c: &common::Ctx, state: &str) -> Vec<Value> {
    let (s, v) = c
        .call("GET", &format!("/mobile-warnings?state={state}"), None)
        .await;
    assert_eq!(s, 200, "{v}");
    v.as_array().unwrap().clone()
}

async fn confirm_quiet_days(c: &common::Ctx, path: &str) {
    let read = || c.call("GET", path, None);
    let coverage = format!("{path}/coverage");
    let certify = |day, reference| {
        c.call(
            "PUT",
            &coverage,
            Some(json!({"day":day,"reference":reference})),
        )
    };
    assert_eq!(read().await.1["feed_state"], "unconfirmed");
    assert_eq!(certify("2026-11-02", "quiet-02").await.0, 204);
    assert_eq!(read().await.1["coverage_through"], Value::Null);
    assert_eq!(certify("2026-11-01", "quiet-01").await.0, 204);
    assert_eq!(certify("2026-11-01", "quiet-01").await.0, 204);
    assert_eq!(certify("2026-11-01", "changed").await.0, 409);
    assert_eq!(certify("2026-11-03", "future").await.0, 422);
    let quiet = read().await.1;
    assert_eq!(quiet["feed_state"], "complete");
    assert_eq!(quiet["last_usage_on"], Value::Null);
    assert_eq!(quiet["volumes"][0]["used_bytes"], "0");
}

async fn scoped_customer_access(c: &common::Ctx, account: &str, path: &str) {
    // Customer keys are confined to their own subscription, including the HTML.
    let keys = [
        ("mine", account.parse().unwrap()),
        ("foreign", Uuid::now_v7()),
    ]
    .map(|(name, id)| Key {
        name: name.into(),
        role: Role::Customer(id),
        secret: format!("{name}-customer-test-token"),
        scope: telco_service::filter::Scope::ALL,
    });
    let router = billd::router(
        c.billd_state.clone(),
        Keys(std::sync::Arc::new(keys.into())),
        None,
    );
    for (name, status) in [("mine", 200), ("foreign", 404)] {
        let r = router
            .clone()
            .oneshot(
                Request::get(format!("{path}/html"))
                    .header(
                        "Authorization",
                        format!("Bearer {name}-customer-test-token"),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), status);
    }

    let denied = router
        .oneshot(
            Request::put(format!("{path}/preference"))
                .header("Authorization", "Bearer foreign-customer-test-token")
                .header("Content-Type", "application/json")
                .body(Body::from(r#"{"enabled":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), 404);
}

#[tokio::test]
async fn measured_threshold_preference_and_dispatch_are_independent_of_cost_warnings() {
    let Some(c) = common::ctx(date!(2026 - 11 - 01)).await else {
        return;
    };
    let (account, sub) = setup(&c).await;
    c.set_today(date!(2026 - 11 - 02)).await;
    let path = format!("/subscriptions/{sub}/mobile-meter");
    let read = || c.call("GET", &path, None);
    let prefs = format!("{path}/preference");
    let pref = |enabled| c.call("PUT", &prefs, Some(json!({"enabled":enabled})));
    confirm_quiet_days(&c, &path).await;
    add(&c, &sub, "below", "2026-11-01", "data", 19_999_999_999).await;
    assert!(queue(&c, "outstanding").await.is_empty());
    assert_eq!(read().await.1["coverage_through"], Value::Null);
    let cover = format!("{path}/coverage");
    let attest = |reference| {
        c.call(
            "PUT",
            &cover,
            Some(json!({"day":"2026-11-01","reference":reference})),
        )
    };
    assert_eq!(attest("quiet-01").await.0, 409);
    assert_eq!(attest("late-feed-01").await.0, 204);
    assert_eq!(read().await.1["feed_state"], "complete");
    assert_eq!(read().await.1["volumes"][0]["percent"], "79.9");
    add(&c, &sub, "at", "2026-11-02", "data", 1).await;
    add(&c, &sub, "at", "2026-11-02", "data", 1).await;
    let warnings = queue(&c, "outstanding").await;
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["kind"], "allowance");
    assert_eq!(read().await.1["notices"][0]["kind"], "allowance");
    let notice = warnings[0]["id"].as_str().unwrap();
    let delivery_path = format!("/mobile-warnings/{notice}/delivery");
    let ack = |reference, outcome| {
        c.call(
            "PUT",
            &delivery_path,
            Some(json!({"reference":reference,"outcome":outcome})),
        )
    };
    assert_eq!(ack("try-1", "failed").await.0, 204);
    assert_eq!(ack("try-1", "failed").await.0, 204);
    assert_eq!(ack("try-1", "delivered").await.0, 409);
    assert_eq!(ack("try-2", "delivered").await.0, 204);
    assert_eq!(ack("try-2", "delivered").await.0, 204);
    assert_eq!(
        queue(&c, "delivered").await[0]["deliveries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(pref(false).await.0, 200);
    for (reference, kind, count) in [
        ("high", "data", 80_000_000_000),
        ("voice", "calls-de", 72_000),
        ("sms", "sms", 2_000),
    ] {
        add(&c, &sub, reference, "2026-11-02", kind, count).await;
    }
    let warnings = queue(&c, "outstanding").await;
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings.iter().all(|w| w["kind"] == "excessive"));
    assert_eq!(read().await.1["volumes"][0]["used_bytes"], "100000000000");

    scoped_customer_access(&c, &account, &path).await;
    c.set_today(date!(2026 - 12 - 01)).await;
    let (_, closed) = c.call("GET", &format!("{path}?period=2026-11"), None).await;
    assert_eq!(closed["closed"], true, "{closed}");
    let bills = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await
        .1;
    let last = bills.as_array().unwrap().last().unwrap();
    assert_eq!(
        last["content"]["document"]["data_volumes"],
        closed["volumes"]
    );
    let bytes = c
        .bytes(&format!("/bills/{}/html", last["id"].as_str().unwrap()))
        .await
        .3;
    assert!(
        String::from_utf8(bytes)
            .unwrap()
            .contains("100000000000 von 25000000000 Byte")
    );
    let (status, _, _, pdf) = c
        .bytes(&format!("/bills/{}/pdf", last["id"].as_str().unwrap()))
        .await;
    assert_eq!(status, 200);
    assert!(pdf.starts_with(b"%PDF-"));
    add(&c, &sub, "dec", "2026-12-01", "data", 20_000_000_000).await;
    assert_eq!(queue(&c, "suppressed").await.len(), 1);
    assert_eq!(pref(true).await.0, 200);
    add(&c, &sub, "dec2", "2026-12-01", "data", 1).await;
    assert_eq!(queue(&c, "outstanding").await.len(), 3);
    c.finish().await;
}
