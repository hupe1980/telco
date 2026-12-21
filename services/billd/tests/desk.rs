//! The reads the Desk needs, across both services.

mod common;

use axum::http::StatusCode;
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

#[tokio::test]
async fn customer_pages_reach_equal_names_across_the_boundary() {
    let c = ctx!(date!(2026 - 10 - 01));
    for i in 0..22 {
        c.call("POST", "/customers", Some(json!({ "name": format!("Muster {}", i / 8), "street": "S", "postcode": "1", "city": "C", "consumer": true, "salutation": "sie" }))).await;
    }
    let (_, many) = c.call("GET", "/customers?q=Muster", None).await;
    assert_eq!(many["items"].as_array().unwrap().len(), 20, "at most 20");
    let cursor = many["next"].as_str().unwrap();
    let (s, rest) = c
        .call("GET", &format!("/customers?q=Muster&after={cursor}"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{rest}");
    assert!(rest["next"].is_null());
    let ids: std::collections::BTreeSet<_> = [many, rest]
        .into_iter()
        .flat_map(|p| {
            p["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(ids.len(), 22, "equal names cross the page boundary once");
    c.finish().await;
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one story, told in order: search, timeline, books, holds"
)]
async fn search_contracts_timeline_holds_and_books() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (customer, account, contract) = c.signup().await;
    // Search: two characters at least, by name or by customer number.
    let (s, p) = c.call("GET", "/customers?q=E", None).await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("request.invalid"))
    );
    let (s, hits) = c.call("GET", "/customers?q=muster", None).await;
    assert_eq!(s, StatusCode::OK, "{hits}");
    assert_eq!(hits["items"][0]["id"], customer.as_str());
    let number = hits["items"][0]["accounts"][0]["number"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(number.starts_with("KD-"), "{hits}");
    let (_, by_number) = c.call("GET", &format!("/customers?q={number}"), None).await;
    assert_eq!(by_number["items"][0]["id"], customer.as_str());
    let (_, none) = c.call("GET", "/customers?q=%25%25", None).await;
    assert_eq!(
        none,
        json!({"items": [], "next":null}),
        "a % is a character, not a wildcard"
    );
    // The account's contracts with their dates.
    let (s, contracts) = c
        .call(
            "GET",
            &format!("/billing-accounts/{account}/contracts"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{contracts}");
    assert_eq!(contracts[0]["id"], contract.as_str());
    assert_eq!(contracts[0]["last_day_to_cancel"], "2028-08-31");
    // The timeline: only the account's subjects.
    let subjects = format!("billing-account/{account},contract/{contract}");
    let (_, feed) = c
        .call(
            "GET",
            &format!(
                "/events?{}",
                telco_service::testing::filter(&format!(
                    r#"[{{"any":[{{"exact":{{"subject":"billing-account/{account}"}}}},{{"exact":{{"subject":"contract/{contract}"}}}}]}}]"#
                ))
            ),
            None,
        )
        .await;
    let events = feed["events"].as_array().unwrap();
    assert!(!events.is_empty());
    assert!(
        events
            .iter()
            .all(|e| subjects.split(',').any(|s| e["subject"] == s)),
        "{feed}"
    );
    // The same history by subject, selected in the database: what the Desk asks for.
    let (s, by_subject) = c
        .call(
            "GET",
            &format!("/events?subjects={subjects}&limit=500"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{by_subject}");
    assert_eq!(by_subject["events"], feed["events"]);
    // Books: plans with their regular month, golden tests run now; the diff of a book
    // against itself changes nothing.
    let (s, book) = c
        .call("GET", "/price-books/example-fibre@2026-11", None)
        .await;
    assert_eq!(s, StatusCode::OK, "{book}");
    let plan = book["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "glasfaser-1000")
        .unwrap();
    assert_eq!(plan["regular_month"], "59.97", "{plan}");
    assert!(
        book["tests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["passed"] == true),
        "{book}"
    );
    let (s, diff) = c
        .call(
            "GET",
            "/price-books/diff?old=example-fibre@2026-11&new=example-fibre@2026-11",
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{diff}");
    assert!(
        diff["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["delta"] == "0.00")
    );
    let (s, _) = c.call("GET", "/price-books/nope@1", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Holds across accounts: none yet.
    let (s, holds) = c.call("GET", "/holds", None).await;
    assert_eq!(
        (s, holds),
        (StatusCode::OK, json!({"items":[],"next":null}))
    );
    c.finish().await;
}

#[tokio::test]
async fn every_open_hold_is_listed_with_its_customer_and_fix() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (s, cust) = c.call("POST", "/customers", Some(json!({ "name": "Amt Musterstadt", "street": "Rathausplatz 1", "postcode": "12345", "city": "Musterstadt", "consumer": false, "salutation": "sie" }))).await;
    assert_eq!(s, StatusCode::CREATED);
    let (_, acc) = c.call("POST", "/billing-accounts", Some(json!({ "customer": cust["id"], "vat_id": "DE987654321", "buyer_reference": "991-01234-56" }))).await;
    let (_, k) = c.call("POST", "/contracts", Some(json!({ "customer": cust["id"], "billing_account": acc["id"], "start": "2026-10-01", "initial_months": 24, "notice_months": 1, "renews": true, "summary_before_conclusion": false }))).await;
    let k = k["id"].as_str().unwrap();
    c.call(
        "POST",
        &format!("/contracts/{k}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (_, sub) = c.call("POST", &format!("/contracts/{k}/subscriptions"), Some(json!({ "product": "Glasfaser", "plan": "business-fibre", "book_version": "missing@1" }))).await;
    let sid = sub["id"].as_str().unwrap();
    c.call(
        "POST",
        &format!("/subscriptions/{sid}/activation"),
        Some(json!({ "on": "2026-10-05" })),
    )
    .await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let (_, holds) = c.call("GET", "/holds", None).await;
    let h = &holds["items"][0];
    assert_eq!(h["name"], "Amt Musterstadt", "{holds}");
    assert!(h["customer_number"].as_str().unwrap().starts_with("KD-"));
    assert_eq!(h["fix"]["field"], "book_version");
    // Same-day holds cross the historical 500-row ceiling. Each account-month stays reachable.
    sqlx::query("INSERT INTO facts(subject, kind, business_date, data, actor)
        SELECT $1, 'bill-held', DATE '2026-10-05',
          jsonb_build_object('period', to_char(DATE '2000-01-01' + n * interval '1 month', 'YYYY-MM'), 'code', 'test'), 'test'
        FROM generate_series(0, 549) AS n")
        .bind(format!("billing-account/{}", acc["id"].as_str().unwrap()))
        .execute(&c.pool).await.unwrap();
    let mut url = "/holds".to_owned();
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let (s, page) = c.call("GET", &url, None).await;
        assert_eq!(s, StatusCode::OK, "{page}");
        let rows = page["items"].as_array().unwrap();
        assert!(rows.len() <= 50);
        for row in rows {
            assert!(seen.insert(row["period"].as_str().unwrap().to_owned()));
        }
        let Some(next) = page["next"].as_str() else {
            break;
        };
        assert_eq!(rows.len(), 50);
        url = format!("/holds?after={next}");
    }
    assert_eq!(seen.len(), 550);
    c.finish().await;
}

/// A list the feed cannot select by is refused, not read as "everything".
#[tokio::test]
async fn an_empty_or_overlong_subject_list_is_refused() {
    let c = ctx!(date!(2026 - 10 - 01));
    for bad in ["", "contract/a,,contract/b", &["x"; 51].join(",")] {
        let (s, _) = c
            .call("GET", &format!("/events?subjects={bad}"), None)
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    c.finish().await;
}
