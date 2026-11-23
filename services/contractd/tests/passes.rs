//! Scheduled passes on the test clock: once, catch-up, no undo, one instance.

mod common;

use axum::http::StatusCode;
use contractd::passes;
use serde_json::json;
use time::macros::date;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

async fn types(c: &common::Ctx) -> Vec<String> {
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap().to_owned())
        .collect()
}

fn count(types: &[String], t: &str) -> usize {
    types.iter().filter(|x| *x == t).count()
}

#[tokio::test]
async fn thirty_months_one_notice_one_renewal() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let mut day = date!(2026 - 10 - 01);
    while day <= date!(2029 - 03 - 31) {
        c.set_today(day).await;
        c.set_today(day).await; // twice a day changes nothing
        day = day.next_day().unwrap();
    }
    let t = types(&c).await;
    assert_eq!(count(&t, "de.telco.contract.renewal-notice-due"), 1);
    assert_eq!(count(&t, "de.telco.contract.renewed"), 1);
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    let notice = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "de.telco.contract.renewal-notice-due")
        .unwrap();
    assert_eq!(notice["businessdate"], "2028-08-01");
    assert_eq!(notice["data"]["last_day_to_cancel"], "2028-08-31");
    let renewed = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "de.telco.contract.renewed")
        .unwrap();
    assert_eq!(renewed["businessdate"], "2028-10-01");
    c.finish().await;
}

#[tokio::test]
async fn a_skipped_day_is_caught_up_and_going_back_undoes_nothing() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    c.set_today(date!(2028 - 08 - 20)).await; // jumped over the due date 2028-08-01
    assert_eq!(
        count(&types(&c).await, "de.telco.contract.renewal-notice-due"),
        1
    );
    c.set_today(date!(2027 - 01 - 01)).await; // backwards
    c.set_today(date!(2028 - 08 - 21)).await;
    let t = types(&c).await;
    assert_eq!(count(&t, "de.telco.contract.renewal-notice-due"), 1);
    assert_eq!(count(&t, "de.telco.contract.renewed"), 0);
    c.finish().await;
}

#[tokio::test]
async fn a_termination_ends_contract_and_subscriptions_once() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (_, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "G", "plan": "p", "book_version": "1" })),
        )
        .await;
    let sid = sub["id"].as_str().unwrap().to_owned();
    c.call(
        "POST",
        &format!("/subscriptions/{sid}/activation"),
        Some(json!({ "on": "2026-10-01" })),
    )
    .await;
    let (s, t) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2028-08-15" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    c.set_today(date!(2028 - 09 - 30)).await;
    let (_, k) = c.call("GET", &format!("/contracts/{contract}"), None).await;
    assert_eq!(k["state"], "effective", "still running on its last day");
    c.set_today(date!(2028 - 10 - 01)).await;
    c.set_today(date!(2028 - 10 - 02)).await;
    let (_, k) = c.call("GET", &format!("/contracts/{contract}"), None).await;
    assert_eq!(
        (k["state"].clone(), k["ended_on"].clone()),
        (json!("ended"), json!("2028-09-30"))
    );
    let (_, s) = c.call("GET", &format!("/subscriptions/{sid}"), None).await;
    assert_eq!(
        (s["state"].clone(), s["ends_on"].clone()),
        (json!("ended"), json!("2028-09-30"))
    );
    let t = types(&c).await;
    assert_eq!(count(&t, "de.telco.contract.ended"), 1);
    assert_eq!(
        count(&t, "de.telco.contract.renewal-notice-due"),
        0,
        "no notice for a terminated contract"
    );
    c.finish().await;
}

#[tokio::test]
async fn two_instances_never_run_a_pass_together() {
    let c = ctx!(date!(2026 - 10 - 01));
    let mut holder = c.pool.begin().await.unwrap();
    let held: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(0x7e1c_0001_i64)
        .fetch_one(&mut *holder)
        .await
        .unwrap();
    assert!(held);
    let r = passes::renewals(&c.pool, date!(2028 - 08 - 01), 30)
        .await
        .unwrap();
    assert!(r.skipped);
    holder.rollback().await.unwrap();
    let r = passes::renewals(&c.pool, date!(2028 - 08 - 01), 30)
        .await
        .unwrap();
    assert!(!r.skipped);
    c.finish().await;
}
