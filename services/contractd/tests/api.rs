//! The API end to end against `PostgreSQL`.
#![allow(
    clippy::many_single_char_names,
    reason = "c, a, b, s, p, v: context, subscriptions, status, problem, value"
)]

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};
use time::macros::date;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

#[tokio::test]
async fn sign_up_approve_activate() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    let (s, k) = c.call("GET", &format!("/contracts/{contract}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(k["state"], "awaiting_approval");
    assert_eq!(k["initial_term_end"], "2028-09-30");
    assert_eq!(k["last_day_to_cancel"], "2028-08-31");
    assert_eq!(k["renewal_notice_due"], "2028-08-01");

    let (s, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({
                "product": "Glasfaser 1000", "plan": "glasfaser-1000", "book_version": "2026-11"
            })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sub}");
    let sid = sub["id"].as_str().unwrap().to_owned();
    assert_eq!(sub["plans"][0]["from_on"], "2026-10-01");

    // § 54 Abs. 3 TKG: no activation before the approval.
    let (s, p) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/activation"),
            Some(json!({ "on": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(p["code"], "contract.awaiting-approval");
    assert_eq!(p["rule"], "DE-TKG-54-3-approval");

    let (s, _) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({ "approved_on": "2026-10-03" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, sub) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/activation"),
            Some(json!({ "on": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{sub}");
    assert_eq!(sub["state"], "active");
    assert_eq!(sub["active_from"], "2026-10-05");
    c.finish().await;
}

#[tokio::test]
async fn consumer_caps_are_refused_with_their_rule() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (customer, account, _) = c.signup().await;
    let base = json!({ "customer": customer, "billing_account": account, "start": "2026-10-01", "renews": true, "summary_before_conclusion": true });
    let mut long = base.clone();
    long["initial_months"] = json!(36);
    long["notice_months"] = json!(1);
    let (s, p) = c.call("POST", "/contracts", Some(long)).await;
    assert_eq!(
        (s, p["code"].clone(), p["rule"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("contract.term-too-long"),
            json!("DE-TKG-56-1-term")
        )
    );
    let mut notice = base.clone();
    notice["initial_months"] = json!(24);
    notice["notice_months"] = json!(3);
    let (_, p) = c.call("POST", "/contracts", Some(notice)).await;
    assert_eq!(
        (p["code"].clone(), p["rule"].clone()),
        (
            json!("contract.notice-too-long"),
            json!("DE-BGB-309-9-c-notice")
        )
    );
    c.finish().await;
}

#[tokio::test]
async fn an_unapproved_contract_is_voided_with_its_subscriptions() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    let (_, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Glasfaser", "plan": "p", "book_version": "1" })),
        )
        .await;
    let (s, k) = c
        .call("POST", &format!("/contracts/{contract}/void"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{k}");
    assert_eq!(k["state"], "voided");
    let (_, sub) = c
        .call(
            "GET",
            &format!("/subscriptions/{}", sub["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(sub["state"], "voided");
    c.finish().await;
}

#[tokio::test]
async fn terminations_take_effect_on_the_lawful_date() {
    let c = ctx!(date!(2028 - 09 - 10));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-03" })),
    )
    .await;
    let (_, p) = c
        .call(
            "GET",
            &format!("/contracts/{contract}/termination-preview?received_on=2028-08-15"),
            None,
        )
        .await;
    assert_eq!(
        (p["effective"].clone(), p["basis"].clone()),
        (json!("2028-09-30"), json!("initial-term-end"))
    );
    let (_, p) = c
        .call(
            "GET",
            &format!("/contracts/{contract}/termination-preview?received_on=2029-01-31"),
            None,
        )
        .await;
    assert_eq!(p["effective"], "2029-02-28");
    let (s, t) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2028-09-10" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(
        (
            t["effective"].clone(),
            t["basis"].clone(),
            t["rule"].clone()
        ),
        (
            json!("2028-10-10"),
            json!("renewed-one-month"),
            json!("DE-TKG-56-3-renewed")
        )
    );
    let (s, p) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2028-09-11" })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::CONFLICT, json!("contract.already-terminated"))
    );
    c.finish().await;
}

#[tokio::test]
async fn plan_changes_and_identifiers_never_overlap() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (_, a) = c.call("POST", &format!("/contracts/{contract}/subscriptions"), Some(json!({ "product": "Glasfaser", "plan": "glasfaser-1000", "book_version": "2026-11" }))).await;
    let (_, b) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Mobil", "plan": "smart", "book_version": "2026-11" })),
        )
        .await;
    let (a, b) = (
        a["id"].as_str().unwrap().to_owned(),
        b["id"].as_str().unwrap().to_owned(),
    );
    let (s, v) = c.call("POST", &format!("/subscriptions/{a}/plan-change"), Some(json!({ "plan": "glasfaser-2000", "book_version": "2026-11", "from": "2026-11-16" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["plans"],
        json!([
            { "plan": "glasfaser-1000", "book_version": "2026-11", "from_on": "2026-10-01", "to_on": "2026-11-16" },
            { "plan": "glasfaser-2000", "book_version": "2026-11", "from_on": "2026-11-16", "to_on": null },
        ])
    );
    let (s, p) = c
        .call(
            "POST",
            &format!("/subscriptions/{a}/plan-change"),
            Some(json!({ "plan": "x", "book_version": "1", "from": "2026-09-01" })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("request.invalid"))
    );

    let msisdn = json!({ "kind": "msisdn", "value": "+4915112345678", "from": "2026-10-01" });
    let (s, _) = c
        .call(
            "POST",
            &format!("/subscriptions/{a}/identifiers"),
            Some(msisdn.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let mut later = msisdn.clone();
    later["from"] = json!("2027-01-01");
    let (s, p) = c
        .call(
            "POST",
            &format!("/subscriptions/{b}/identifiers"),
            Some(later),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::CONFLICT, json!("identifier.taken"))
    );
    assert!(
        !p.to_string().contains("+4915112345678"),
        "the problem echoes the identifier"
    );
    c.finish().await;
}

#[tokio::test]
async fn concurrent_overlapping_assignments_commit_at_most_once() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    let (_, a) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "A", "plan": "p", "book_version": "1" })),
        )
        .await;
    let (_, b) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "B", "plan": "p", "book_version": "1" })),
        )
        .await;
    let body =
        |_: &str| Some(json!({ "kind": "line", "value": "FTTH-0042", "from": "2026-10-01" }));
    let (pa, pb) = (
        format!("/subscriptions/{}/identifiers", a["id"].as_str().unwrap()),
        format!("/subscriptions/{}/identifiers", b["id"].as_str().unwrap()),
    );
    let (ra, rb) = tokio::join!(
        c.call("POST", &pa, body("a")),
        c.call("POST", &pb, body("b"))
    );
    let ok = [ra.0, rb.0]
        .iter()
        .filter(|s| **s == StatusCode::OK)
        .count();
    assert_eq!(ok, 1, "{ra:?} {rb:?}");
    c.finish().await;
}

#[tokio::test]
async fn addons_do_not_extend_the_term_without_consent() {
    let c = ctx!(date!(2027 - 03 - 01));
    let (_, _, contract) = c.signup().await;
    let addon = json!({ "product": "TV", "plan": "tv", "book_version": "1", "term_months": 24 });
    let (s, p) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(addon.clone()),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone(), p["rule"].clone()),
        (
            StatusCode::CONFLICT,
            json!("contract.addon-extends-term"),
            json!("DE-TKG-66-3-addon")
        )
    );
    let mut consent = addon;
    consent["term_extension_consent"] = json!(true);
    let (s, _) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(consent),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (_, k) = c.call("GET", &format!("/contracts/{contract}"), None).await;
    assert_eq!(k["initial_term_end"], "2029-02-28");
    c.finish().await;
}

#[tokio::test]
async fn every_route_but_the_open_ones_needs_the_token() {
    let c = ctx!(date!(2026 - 10 - 01));
    let id = "00000000-0000-0000-0000-000000000000";
    // Every route of the one route table, except the open ones.
    let routes: Vec<(&str, String)> = contractd::api::ROUTES
        .iter()
        .filter(|(_, p)| !contractd::api::OPEN.contains(p))
        .map(|(m, p)| (*m, p.replace("{id}", id)))
        .collect();
    for (m, p) in &routes {
        for token in [None, Some("wrong-token-0123456789")] {
            let (s, v) = c.raw(m, p, Some("{}".into()), token).await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {p} {token:?}");
            assert_eq!(v["code"], "auth.missing");
        }
    }
    // The status is behind the token; the probes are not on the public port at all.
    let (s, _) = c.raw("GET", "/status", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    for probe in ["/health", "/livez", "/readyz", "/metrics"] {
        assert_eq!(
            c.raw("GET", probe, None, None).await.0,
            StatusCode::NOT_FOUND,
            "{probe}"
        );
    }
    let (s, h) = c.call("GET", "/status", None).await;
    assert_eq!(h["today"], telco_core::period::iso(c.today()));
    assert_eq!((s, h["database"].clone()), (StatusCode::OK, json!("ok")));
    c.finish().await;
}

#[tokio::test]
async fn strict_bodies_and_limits() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (s, p) = c.call("POST", "/customers", Some(json!({ "name": "X", "street": "S", "postcode": "1", "city": "C", "consumer": true, "salutation": "sie", "nickname": "y" }))).await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("request.invalid"))
    );
    assert!(p["detail"].as_str().unwrap().contains("unbekanntes Feld"));
    let (s, p) = c.call("POST", "/customers", Some(json!({ "name": "Erika Geheim", "street": "S", "postcode": "1", "city": "C", "consumer": "yes", "salutation": "sie" }))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        !p.to_string().contains("yes"),
        "a wrong value is echoed: {p}"
    );
    let big = format!("{{\"name\":\"{}\"}}", "x".repeat(70_000));
    let (s, p) = c
        .raw("POST", "/customers", Some(big), Some(common::TOKEN))
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::PAYLOAD_TOO_LARGE, json!("request.too-large"))
    );
    c.finish().await;
}

/// The types of the feed's events under `filter`.
async fn feed_types(c: &common::Ctx, filter: &str) -> (StatusCode, Vec<String>) {
    let (s, page) = c
        .call(
            "GET",
            &format!("/events?{}", telco_service::testing::filter(filter)),
            None,
        )
        .await;
    let types = page["events"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| e["type"].as_str().unwrap_or_default().to_owned())
        .collect();
    (s, types)
}

#[tokio::test]
async fn the_feed_is_ordered_complete_and_free_of_personal_data() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-02" })),
    )
    .await;
    let (_, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Glasfaser", "plan": "p", "book_version": "1" })),
        )
        .await;
    let sid = sub["id"].as_str().unwrap();
    c.call(
        "POST",
        &format!("/subscriptions/{sid}/identifiers"),
        Some(json!({ "kind": "msisdn", "value": "+4915112345678", "from": "2026-10-01" })),
    )
    .await;
    let (_, feed) = c.call("GET", "/events?after=0&limit=500", None).await;
    let types: Vec<&str> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "de.telco.customer.created",
            "de.telco.billing-account.created",
            "de.telco.contract.created",
            "de.telco.product.changed",
            "de.telco.contract.approved",
            "de.telco.product.changed",
            "de.telco.subscription.created",
            "de.telco.subscription.identifier-assigned",
        ]
    );
    let text = feed.to_string();
    for secret in [
        "Erika",
        "Mustermann",
        "Hauptstr",
        "Musterstadt",
        "+4915112345678",
    ] {
        assert!(!text.contains(secret), "{secret} leaked into the feed");
    }
    let next = feed["next"].as_i64().unwrap();
    let (_, rest) = c.call("GET", &format!("/events?after={next}"), None).await;
    assert_eq!(rest["events"], Value::Array(vec![]));

    // Every event is a CloudEvents 1.0 envelope an outside subscriber can route on.
    let first = &feed["events"][0];
    assert_eq!(first["specversion"], "1.0");
    assert_eq!(first["source"], "urn:telco:contractd");
    assert_eq!(first["datacontenttype"], "application/json");
    assert!(first["subject"].as_str().unwrap().starts_with("customer/"));
    assert!(first["time"].as_str().unwrap().ends_with('Z'));
    assert_eq!(first["businessdate"], "2026-10-01");
    // In recording order: telco's ids are UUIDv7, so their text sorts by time; the page's
    // `next` is the cursor, and the envelope carries no feed position.
    let events = feed["events"].as_array().unwrap();
    let ids: Vec<&str> = events.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
    assert!(next > 0);
    assert!(events.iter().all(|e| e.get("sequence").is_none()
        && e["partitionkey"] == e["subject"]
        && e["dataclassification"] == "confidential"));

    // A subscriber asks for the types it cares about, with a Subscriptions API filter.
    let (s, picked) = feed_types(
        &c,
        r#"[{"any":[{"prefix":{"type":"de.telco.contract."}},{"exact":{"type":"de.telco.customer.created"}}]}]"#,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        picked,
        [
            "de.telco.customer.created",
            "de.telco.contract.created",
            "de.telco.contract.approved",
        ]
    );
    let (s, _) = feed_types(&c, r#"[{"regex":{"type":"."}}]"#).await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "an unknown dialect is refused"
    );
    c.finish().await;
}

#[tokio::test]
async fn the_transparency_block() {
    let c = ctx!(date!(2026 - 11 - 30));
    let (_, _, contract) = c.signup().await;
    let (s, b) = c
        .call("GET", &format!("/contracts/{contract}/transparency"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (
            b["minimum_term_end"].clone(),
            b["last_day_to_cancel"].clone()
        ),
        (json!("30.09.2028"), json!("31.08.2028"))
    );
    assert_eq!(b["rule"], "DE-TKTV-4-block");
    c.finish().await;
}

#[tokio::test]
async fn restriction_rules() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    let (_, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "G", "plan": "p", "book_version": "1" })),
        )
        .await;
    let sid = sub["id"].as_str().unwrap();
    let (s, p) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/restriction"),
            Some(json!({ "on": "2026-10-02" })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::CONFLICT, json!("subscription.transition"))
    );
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    c.call(
        "POST",
        &format!("/subscriptions/{sid}/activation"),
        Some(json!({ "on": "2026-10-01" })),
    )
    .await;
    let (_, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/restriction"),
            Some(json!({ "on": "2026-10-02" })),
        )
        .await;
    assert_eq!(v["state"], "restricted");
    let (_, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/restriction-lift"),
            Some(json!({ "on": "2026-10-03" })),
        )
        .await;
    assert_eq!(v["state"], "active");
    c.finish().await;
}

#[tokio::test]
async fn a_plan_change_on_the_first_day_replaces_the_assignment() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    let (_, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "G", "plan": "glasfaser-1000", "book_version": "2026-11" })),
        )
        .await;
    let sid = sub["id"].as_str().unwrap();
    let (s, v) = c.call("POST", &format!("/subscriptions/{sid}/plan-change"), Some(json!({ "plan": "glasfaser-2000", "book_version": "2026-11", "from": "2026-10-01" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["plans"],
        json!([{ "plan": "glasfaser-2000", "book_version": "2026-11", "from_on": "2026-10-01", "to_on": null }])
    );
    c.finish().await;
}

#[tokio::test]
async fn terminating_voids_ordered_and_winds_down_active_subscriptions() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (_, active) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "G", "plan": "p", "book_version": "1" })),
        )
        .await;
    let (_, ordered) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "TV", "plan": "tv", "book_version": "1" })),
        )
        .await;
    let (active, ordered) = (
        active["id"].as_str().unwrap().to_owned(),
        ordered["id"].as_str().unwrap().to_owned(),
    );
    c.call(
        "POST",
        &format!("/subscriptions/{active}/activation"),
        Some(json!({ "on": "2026-10-01" })),
    )
    .await;
    let (s, _) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2028-08-15" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, a) = c
        .call("GET", &format!("/subscriptions/{active}"), None)
        .await;
    assert_eq!(
        (a["state"].clone(), a["ends_on"].clone()),
        (json!("terminating"), json!("2028-09-30"))
    );
    let (_, o) = c
        .call("GET", &format!("/subscriptions/{ordered}"), None)
        .await;
    assert_eq!(o["state"], "voided");
    c.finish().await;
}
