//! `telco demo` against the reference services: a year, and the proof it adds up.

#[path = "common/charging.rs"]
mod charging;
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::routing::any;
use serde_json::json;
use telco::demo::{Target, run};
use time::macros::date;

#[tokio::test]
async fn a_year_adds_up_to_the_cent() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    // A year in under a minute.
    let (charging_url, _, server) = charging::start(&c).await;
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        run(Target {
            contractd: c.contractd_url.clone(),
            billd: c.billd_url.clone(),
            accountingd: c.accounting_url.clone(),
            usaged: None,
            chargingd: charging_url,
            token: common::TOKEN.into(),
        }),
    )
    .await
    .expect("the demo finishes within a minute")
    .expect("the demo runs");
    assert!(out.findings.is_empty(), "{:#?}", out.findings);
    assert_eq!(out.credit_notes, 1);
    assert!(out.bills >= 25, "three accounts over a year: {}", out.bills);
    assert_eq!(
        out.held, 1,
        "the public authority's first bill waits for an e-mail"
    );
    assert!(
        out.sentence()
            .contains("0 Cent Differenz. 1 Rechnung wartet auf eine E-Mail-Adresse"),
        "{}",
        out.sentence()
    );
    server.abort();
    c.finish().await;
}

#[tokio::test]
async fn it_refuses_a_system_clock_before_writing_anything() {
    let calls = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let (c2, w2) = (calls.clone(), writes.clone());
    let app = Router::new().fallback(any(move |req: axum::extract::Request| {
        let (c, w) = (c2.clone(), w2.clone());
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            if req.method() != axum::http::Method::GET {
                w.fetch_add(1, Ordering::SeqCst);
            }
            axum::Json(json!({ "status": "ok", "clock": "system" }))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let err = run(Target {
        contractd: url.clone(),
        accountingd: url.clone(),
        usaged: None,
        chargingd: url.clone(),
        billd: url,
        token: "a-token-0123456789".into(),
    })
    .await
    .unwrap_err();
    assert!(err.contains("Systemuhr"), "{err}");
    assert_eq!(writes.load(Ordering::SeqCst), 0, "nothing was written");
    assert!(!err.contains("a-token"), "the token is never printed");
}

#[tokio::test]
async fn why_explains_a_sealed_line_and_never_prints_the_token() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (charging_url, _, server) = charging::start(&c).await;
    let out = run(Target {
        contractd: c.contractd_url.clone(),
        billd: c.billd_url.clone(),
        accountingd: c.accounting_url.clone(),
        usaged: None,
        chargingd: charging_url,
        token: common::TOKEN.into(),
    })
    .await
    .unwrap();
    assert!(out.findings.is_empty());
    // Every line of every bill the year sealed is explained, recomputed and cited.
    let sealed: Vec<String> = sqlx::query_scalar(
        "SELECT b.id::text FROM bills b JOIN available_bill_replays r ON r.bill_id = b.id ORDER BY b.number",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert!(sealed.len() > 5, "{sealed:?}");
    for bill in &sealed {
        let e = telco::why::explanation(&c.billd_url, common::TOKEN, bill)
            .await
            .unwrap();
        assert!(e.number.starts_with("RE-"));
        for line in &e.lines {
            assert_eq!(
                line.verdict,
                telco_core::explain::Verdict::Confirmed,
                "{} line {}: {line:#?}",
                e.number,
                line.line
            );
            assert!(
                !line.claims.is_empty() && line.claims.iter().all(|c| !c.cites.is_empty()),
                "{} line {}",
                e.number,
                line.line
            );
        }
    }
    let err = telco::why::explanation("http://127.0.0.1:1", common::TOKEN, &sealed[0])
        .await
        .unwrap_err();
    assert!(!err.contains(common::TOKEN), "{err}");
    server.abort();
    c.finish().await;
}

#[tokio::test]
async fn sealed_rating_cases_replay_after_a_year_of_estate_changes() {
    use telco_core::replay::BillReplay;
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (charging_url, _, server) = charging::start(&c).await;
    let demo = run(Target {
        contractd: c.contractd_url.clone(),
        billd: c.billd_url.clone(),
        accountingd: c.accounting_url.clone(),
        usaged: None,
        chargingd: charging_url,
        token: common::TOKEN.into(),
    })
    .await
    .unwrap();
    assert!(demo.findings.is_empty());
    let bills: Vec<(uuid::Uuid, String, String)> =
        sqlx::query_as("SELECT id, number, kind FROM bills ORDER BY number")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    let mut saw_usage = false;
    let mut saw_credit = false;
    for (id, number, kind) in bills {
        let path = format!("/bill-replays/{number}");
        let (status, case) = c.call("GET", &path, None).await;
        if kind == "credit-note" {
            assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
            saw_credit = true;
            continue;
        }
        assert_eq!(status, axum::http::StatusCode::OK, "{case}");
        assert!(case.get("document").is_none());
        assert!(case["expected"].get("document").is_none());
        assert!(case["facts"].get("recipient").is_none());
        let bytes = telco::replay::export(&c.billd_url, &id.to_string(), Some(common::TOKEN))
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            case
        );
        let fixture: BillReplay = serde_json::from_value(case).unwrap();
        fixture.verify(&|r| c.billd_state.books.get(r)).unwrap();
        assert_eq!(fixture.number, number);
        saw_usage |= !fixture.facts.usage.is_empty();
    }
    assert!(saw_usage && saw_credit);
    for (token, expected) in [
        (None, axum::http::StatusCode::UNAUTHORIZED),
        (
            Some(telco_service::testing::BI_TOKEN),
            axum::http::StatusCode::FORBIDDEN,
        ),
        (
            Some(telco_service::testing::CRM_TOKEN),
            axum::http::StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            c.raw("GET", "/bill-replays/RE-2026-000001", None, token)
                .await
                .0,
            expected
        );
    }
    assert!(
        sqlx::query("UPDATE bill_replays SET facts = '{}'")
            .execute(&c.pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM bill_replays")
            .execute(&c.owner)
            .await
            .is_err()
    );
    server.abort();
    c.finish().await;
}
