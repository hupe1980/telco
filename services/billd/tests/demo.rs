//! `telco demo` against the reference services: a year, and the proof it adds up.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::routing::any;
use serde_json::json;
use telco_cli::demo::{Target, run};
use time::macros::date;

#[tokio::test]
async fn a_year_adds_up_to_the_cent() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    // A year in under a minute.
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        run(Target {
            contractd: c.contractd_url.clone(),
            billd: c.billd_url.clone(),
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
    let out = run(Target {
        contractd: c.contractd_url.clone(),
        billd: c.billd_url.clone(),
        token: common::TOKEN.into(),
    })
    .await
    .unwrap();
    assert!(out.findings.is_empty());
    let bill: String = sqlx::query_scalar("SELECT id::text FROM bills ORDER BY number LIMIT 1")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let (number, lines) = telco_cli::why::lines(&c.billd_url, common::TOKEN, &bill, None)
        .await
        .unwrap();
    assert!(number.starts_with("RE-"));
    assert!(
        !lines.is_empty()
            && lines
                .iter()
                .all(|l| !l.why.is_empty() && l.amount.ends_with('€'))
    );
    let (_, one) = telco_cli::why::lines(&c.billd_url, common::TOKEN, &bill, Some(1))
        .await
        .unwrap();
    assert_eq!(one, lines[..1]);
    let err = telco_cli::why::lines("http://127.0.0.1:1", common::TOKEN, &bill, None)
        .await
        .unwrap_err();
    assert!(!err.contains(common::TOKEN), "{err}");
    let err = telco_cli::why::lines(&c.billd_url, common::TOKEN, &bill, Some(99))
        .await
        .unwrap_err();
    assert!(err.contains("keine Zeile 99"), "{err}");
    c.finish().await;
}
