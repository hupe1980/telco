//! Bills end to end: sealing on the test clock, corrections, the open bill, the final bill,
//! credit notes, usage, gapless numbers and the ledger.

mod common;
#[path = "billing/usage_door.rs"]
mod usage_door;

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

const BOOK: &str = "example-fibre@2026-11";

/// A fibre customer: contract from 2026-10-01 (approved), subscription active from
/// `active`. Returns (account, contract, subscription).
async fn fibre(c: &common::Ctx, active: &str, book: &str) -> (String, String, String) {
    let (_, account, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (s, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Glasfaser", "plan": "glasfaser-1000", "book_version": book })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sub}");
    let sid = sub["id"].as_str().unwrap().to_owned();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/activation"),
            Some(json!({ "on": active })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    (account, contract, sid)
}

async fn bills(c: &common::Ctx, account: &str) -> Vec<Value> {
    let (s, v) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array().unwrap().clone()
}

fn lines(bill: &Value) -> Vec<(String, String)> {
    bill["content"]["totals"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["label"].as_str().unwrap().to_owned(),
                l["amount"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn s(a: &str, b: &str) -> (String, String) {
    (a.to_owned(), b.to_owned())
}

async fn usage(
    c: &common::Ctx,
    sub: &str,
    id: &str,
    day: &str,
    seconds: u64,
) -> (StatusCode, Value) {
    c.call("POST", "/usage", Some(json!({ "records": [{ "subscription": sub, "id": id, "kind": "calls-mobile", "date": day, "quantity": seconds }] })))
        .await
}

#[tokio::test]
async fn the_first_two_bills() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, sub) = fibre(&c, "2026-10-05", BOOK).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let (st, _) = usage(&c, &sub, "c1", "2026-10-12", 754).await;
    assert_eq!(st, StatusCode::OK);
    c.set_today(date!(2026 - 11 - 01)).await;
    let b = bills(&c, &account).await;
    assert_eq!(b.len(), 2);
    assert_eq!(
        (b[0]["number"].as_str(), b[0]["gross"].as_str()),
        (Some("RE-2026-000001"), Some("96.10"))
    );
    assert_eq!(
        lines(&b[0]),
        [
            s("Glasfaser 1000", "43.54"),
            s("Telefon-Flat Festnetz", "4.35"),
            s("Router", "4.35"),
            s("Bereitstellung", "69.99"),
            s("Aktionsrabatt (Monat 1 von 3)", "-26.13"),
        ]
    );
    assert_eq!(
        (b[1]["number"].as_str(), b[1]["gross"].as_str()),
        (Some("RE-2026-000002"), Some("32.44"))
    );
    assert!(lines(&b[1]).contains(&s("Anrufe in Mobilfunknetze (13 Min.)", "2.47")));
    c.finish().await;
}

#[tokio::test]
async fn explain_lines_and_compare_adjacent_seals_by_rules() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = fibre(&c, "2026-10-05", BOOK).await;
    for day in [
        date!(2026 - 10 - 05),
        date!(2026 - 11 - 01),
        date!(2026 - 12 - 01),
        date!(2027 - 01 - 01),
    ] {
        c.set_today(day).await;
    }
    let list = bills(&c, &account).await;
    let path = |i: usize| format!("/bills/{}/comparison", list[i]["id"].as_str().unwrap());
    let explanation = |i: usize| format!("/bills/{}/explanation", list[i]["id"].as_str().unwrap());
    let (s, first_month) = c.call("GET", &explanation(0), None).await;
    assert_eq!(s, StatusCode::OK, "{first_month}");
    let base = &first_month["lines"][0];
    assert_eq!(base["verdict"], json!({"status":"confirmed"}), "{base}");
    assert_eq!(base["claims"][0]["kind"], "price");
    assert_eq!(base["claims"][1]["kind"], "proration");
    assert_eq!(base["claims"][1]["values"]["active"], "27");
    assert!(
        base["claims"][1]["cites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "contract" && c["event"] == "start" && c["date"] == "2026-10-05"),
        "{base}"
    );
    let (s, missing) = c
        .call(
            "GET",
            &format!("/bills/{}/explanation", uuid::Uuid::nil()),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{missing}");
    let (s, first) = c.call("GET", &path(0), None).await;
    assert_eq!(s, StatusCode::OK, "{first}");
    assert_eq!(first["refusal"], "first");
    let (s, evidence) = c.call("GET", &path(3), None).await;
    assert_eq!(s, StatusCode::OK, "{evidence}");
    assert_eq!(evidence["previous"], list[2]["id"]);
    assert_eq!(evidence["seal"], list[3]["sha256"]);
    assert!(evidence["refusal"].is_null(), "{evidence}");
    let discount = evidence["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "discount")
        .unwrap();
    assert_eq!(discount["cause"], "discount-ended", "{evidence}");
    assert_eq!(discount["new_lines"], json!([]));
    assert_eq!(discount["delta"], evidence["gross_delta"]);
    let totals = &evidence["reconciliation"];
    assert_eq!(totals["previous_gross"], list[2]["gross"]);
    assert_eq!(totals["current_gross"], list[3]["gross"]);
    assert_eq!(totals["position_delta"], discount["delta"]);
    assert_eq!(totals.get("additional_vat_delta"), Some(&Value::Null));
    let (_, note) = c
        .call(
            "POST",
            &format!("/bills/{}/credit-note", list[2]["id"].as_str().unwrap()),
            Some(json!({"reason":"Prüffall"})),
        )
        .await;
    assert_eq!(note["kind"], "credit-note", "{note}");
    let (_, withdrawn) = c.call("GET", &path(3), None).await;
    assert_eq!(withdrawn["refusal"], "cancelled");
    assert_eq!(withdrawn["changes"], json!([]));
    c.finish().await;
}

#[tokio::test]
async fn a_plan_change_corrects_itself_and_every_cent_adds_up() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, sub) = fibre(&c, "2026-10-05", BOOK).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    usage(&c, &sub, "c1", "2026-10-12", 754).await;
    c.set_today(date!(2026 - 11 - 01)).await;
    let (st, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sub}/plan-change"),
            Some(json!({ "plan": "glasfaser-2000", "book_version": BOOK, "from": "2026-11-16" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // The open bill on 20 November is what 1 December will seal.
    c.set_today(date!(2026 - 11 - 20)).await;
    let (_, open) = c
        .call(
            "GET",
            &format!("/billing-accounts/{account}/open-bill"),
            None,
        )
        .await;
    c.set_today(date!(2026 - 12 - 01)).await;
    let b = bills(&c, &account).await;
    let dec = &b[2];
    assert_eq!(
        lines(dec),
        [
            s("Glasfaser 2000", "59.99"),
            s("Telefon-Flat Festnetz", "4.99"),
            s("Router", "4.99"),
            s("Korrektur November 2026: Glasfaser 2000", "5.00"),
            s(
                "Korrektur November 2026: Aktionsrabatt (Monat 2 von 3)",
                "15.00"
            ),
        ]
    );
    assert_eq!(
        open["totals"], dec["content"]["totals"],
        "the open bill equals the sealed bill"
    );

    c.set_today(date!(2027 - 01 - 01)).await;
    let b = bills(&c, &account).await;
    let sum: f64 = b
        .iter()
        .map(|x| x["gross"].as_str().unwrap().parse::<f64>().unwrap())
        .sum();
    // Worked out by hand per month of service: October 96,10; November 54,99 + 4,99 + 4,99
    // − 15,00 + 2,47 = 52,44; December 69,97; January 69,97.
    assert!(
        (sum - (96.10 + 52.44 + 69.97 + 69.97)).abs() < 0.001,
        "bills sum to {sum}"
    );
    c.finish().await;
}

#[tokio::test]
async fn the_final_bill_credits_unused_days_and_ends_billing() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, contract, sub) = fibre(&c, "2026-10-01", BOOK).await;
    // A jump of 26 months: every month is sealed in order, December 2028 in advance in full.
    c.set_today(date!(2028 - 12 - 02)).await;
    assert_eq!(
        bills(&c, &account).await.len(),
        27,
        "October 2026 to December 2028"
    );
    // Only now does a (backdated) termination for 15 December arrive.
    let (st, t) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2028-08-15", "requested_on": "2028-12-15" })),
        )
        .await;
    assert_eq!(
        (st, t["effective"].clone()),
        (StatusCode::OK, json!("2028-12-15"))
    );
    c.set_today(date!(2029 - 01 - 02)).await;
    let b = bills(&c, &account).await;
    assert_eq!(b.len(), 28);
    let last = b.last().unwrap();
    assert_eq!(last["kind"], "final");
    let settlement = c.settlement(last["id"].as_str().unwrap()).await;
    assert_eq!(settlement["open"], last["gross"]);
    let path = format!("/bill-replays/{}", last["number"].as_str().unwrap());
    let (status, case) = c.call("GET", &path, None).await;
    assert_eq!(status, StatusCode::OK);
    let replay: telco_core::replay::BillReplay = serde_json::from_value(case).unwrap();
    let rated = replay.verify(&|r| c.billd_state.books.get(r)).unwrap();
    assert!(
        rated
            .charges
            .iter()
            .any(|c| c.kind == telco_core::bill::LineKind::Correction)
    );
    assert_eq!(
        lines(last),
        [
            s("Korrektur Dezember 2028: Glasfaser 1000", "-25.80"),
            s("Korrektur Dezember 2028: Telefon-Flat Festnetz", "-2.58"),
            s("Korrektur Dezember 2028: Router", "-2.58"),
        ]
    );
    let numbers: Vec<&str> = b.iter().map(|x| x["number"].as_str().unwrap()).collect();
    let mut expected: Vec<String> = (1..=27).map(|n| format!("RE-2028-{n:06}")).collect();
    expected.push("RE-2029-000001".into());
    assert_eq!(numbers, expected, "gapless series per year");
    c.set_today(date!(2029 - 04 - 01)).await;
    assert_eq!(
        bills(&c, &account).await.len(),
        28,
        "nothing after the final bill"
    );
    let (status, refusal) = usage(&c, &sub, "after-final", "2029-04-01", 61).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refusal["code"], "usage.period-closed");
    c.finish().await;
}

#[tokio::test]
async fn credit_notes_reverse_once_and_the_ledger_follows() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, sub) = fibre(&c, "2026-10-05", BOOK).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    usage(&c, &sub, "c1", "2026-10-12", 754).await;
    c.set_today(date!(2026 - 11 - 01)).await;
    let (_, bal) = c
        .call("GET", &format!("/billing-accounts/{account}/balance"), None)
        .await;
    assert_eq!(
        bal["receivable"], "128.54",
        "96,10 + 32,44, read from the ledger"
    );

    let nov = bills(&c, &account).await[1]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, p) = c
        .call(
            "POST",
            &format!("/bills/{nov}/credit-note"),
            Some(json!({ "reason": "  " })),
        )
        .await;
    assert_eq!(
        (st, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("request.invalid"))
    );
    let (st, note) = c
        .call(
            "POST",
            &format!("/bills/{nov}/credit-note"),
            Some(json!({ "reason": "Doppelt versandt" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{note}");
    assert_eq!(
        (
            note["number"].clone(),
            note["kind"].clone(),
            note["gross"].clone()
        ),
        (
            json!("ST-2026-000001"),
            json!("credit-note"),
            json!("-32.44")
        )
    );
    assert_eq!(note["content"]["cites"], "RE-2026-000002");
    let (st, p) = c
        .call(
            "POST",
            &format!("/bills/{nov}/credit-note"),
            Some(json!({ "reason": "again" })),
        )
        .await;
    assert_eq!(
        (st, p["code"].clone()),
        (StatusCode::CONFLICT, json!("bill.already-credited"))
    );
    let (st, p) = c
        .call(
            "POST",
            &format!("/bills/{}/credit-note", note["id"].as_str().unwrap()),
            Some(json!({ "reason": "x" })),
        )
        .await;
    assert_eq!(
        (st, p["code"].clone()),
        (StatusCode::CONFLICT, json!("bill.not-creditable"))
    );

    let r = c.set_today(date!(2026 - 11 - 02)).await;
    assert_eq!(r["passes"]["posted"], 1);
    let r = c.set_today(date!(2026 - 11 - 02)).await;
    assert_eq!(r["passes"]["posted"], 0, "nothing is booked twice");
    let (_, bal) = c
        .call("GET", &format!("/billing-accounts/{account}/balance"), None)
        .await;
    assert_eq!(bal["receivable"], "96.10");
    let settlement = c.settlement(&nov).await;
    assert_eq!(settlement["credits"], "-32.44");
    assert_eq!(settlement["open"], "0.00");
    c.ledger.audit().await.expect("the ledger audit passes");
    c.finish().await;
}

#[tokio::test]
async fn a_refused_booking_is_parked_not_lost() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = fibre(&c, "2026-10-01", BOOK).await;
    let bill = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bills (id, billing_account_id, period, number, kind, sealed_on, prices, net, vat, gross, content, sha256)
         VALUES ($1, $2::uuid, '2030-01-01', 'RE-2099-000001', 'invoice', '2030-01-01', 'gross', 0, 0, 1, '{}', repeat('0', 64))",
    )
    .bind(bill)
    .bind(&account)
    .execute(&c.pool)
    .await
    .unwrap();
    let unbalanced = json!({ "key": "RE-2099-000001", "date": "2026-09-30", "kind": "invoice", "reference": "RE-2099-000001", "sha256": "0".repeat(64),
        "postings": [{ "account": "Assets:Receivables:Atest", "side": "debit", "amount": "1.00" }] });
    sqlx::query("INSERT INTO booking_drafts (id, bill_id, entry, created_on) VALUES ($1, $2, $3, '2026-10-01')")
        .bind(uuid::Uuid::now_v7())
        .bind(bill)
        .bind(&unbalanced)
        .execute(&c.pool)
        .await
        .unwrap();
    c.assert_pending_finance("2026-09", 1).await;
    assert_eq!(c.call("GET", "/finance-close/2026-09", None).await.0, 403);
    assert_eq!(
        c.raw(
            "GET",
            "/finance-close/2030-13",
            None,
            Some("test-finance-token")
        )
        .await
        .0,
        422
    );
    let r = c.set_today(date!(2026 - 10 - 02)).await;
    assert_eq!(r["passes"]["parked"], 1, "{r}");
    let (state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT state, reason FROM booking_drafts WHERE bill_id = $1")
            .bind(bill)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(state, "parked");
    assert!(reason.is_some_and(|r| !r.is_empty()));
    c.assert_pending_finance("2026-09", 1).await;
    c.assert_pending_finance("2030-02", 0).await;
    let preview = reqwest::Client::new()
        .get(format!(
            "{}/finance/exports/preview?month=2026-09",
            c.accounting_url
        ))
        .bearer_auth(common::PREPARER_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(preview.status(), StatusCode::CONFLICT);
    assert_eq!(
        preview.json::<Value>().await.unwrap()["code"],
        "datev.pending"
    );
    c.finish().await;
}

#[tokio::test]
async fn usage_is_idempotent_strict_and_closes_with_the_bill() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, _, sub) = fibre(&c, "2026-10-05", BOOK).await;
    let (st, r) = usage(&c, &sub, "c1", "2026-10-12", 754).await;
    assert_eq!((st, r["accepted"].clone()), (StatusCode::OK, json!(1)));
    let (_, r) = usage(&c, &sub, "c1", "2026-10-12", 754).await;
    assert_eq!(
        (r["accepted"].clone(), r["duplicates"].clone()),
        (json!(0), json!(1))
    );
    let (st, p) = usage(&c, &sub, "c1", "2026-10-12", 999).await;
    assert_eq!(
        (st, p["code"].clone()),
        (StatusCode::CONFLICT, json!("usage.conflict"))
    );
    let (st, p) = usage(
        &c,
        "00000000-0000-0000-0000-000000000000",
        "x",
        "2026-10-12",
        1,
    )
    .await;
    assert_eq!(
        (st, p["code"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("usage.unknown-subscription")
        )
    );
    let many: Vec<Value> = (0..1001).map(|i| json!({ "subscription": sub, "id": format!("m{i}"), "kind": "calls-mobile", "date": "2026-10-12", "quantity": 1 })).collect();
    let (st, _) = c
        .raw(
            "POST",
            "/usage",
            Some(json!({ "records": many }).to_string()),
            Some(common::TOKEN),
        )
        .await;
    assert!(
        st == StatusCode::UNPROCESSABLE_ENTITY || st == StatusCode::PAYLOAD_TOO_LARGE,
        "{st}"
    );
    c.set_today(date!(2026 - 11 - 01)).await;
    let (status, replay) = usage(&c, &sub, "c1", "2026-10-12", 754).await;
    assert_eq!(
        (status, replay["duplicates"].clone()),
        (StatusCode::OK, json!(1))
    );
    let (_, changed) = usage(&c, &sub, "c1", "2026-10-12", 755).await;
    assert_eq!(changed["code"], "usage.conflict");
    let (st, p) = usage(&c, &sub, "late", "2026-10-30", 60).await;
    assert_eq!(
        (st, p["code"].clone()),
        (StatusCode::CONFLICT, json!("usage.period-closed"))
    );
    c.finish().await;
}

#[tokio::test]
async fn a_held_bill_leaves_no_gap_and_concurrent_seals_bill_once() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (good, _, _) = fibre(&c, "2026-10-01", BOOK).await;
    let (held, _, _) = fibre(&c, "2026-10-01", "missing@1").await;
    let state_a = c.app.clone();
    let _ = state_a;
    let (a, b) = tokio::join!(
        c.call("PUT", "/clock", Some(json!({ "today": "2026-10-02" }))),
        c.call("PUT", "/clock", Some(json!({ "today": "2026-10-02" }))),
    );
    assert_eq!((a.0, b.0), (StatusCode::OK, StatusCode::OK));
    c.set_today(date!(2026 - 11 - 01)).await;
    let numbers: Vec<String> = bills(&c, &good)
        .await
        .iter()
        .map(|x| x["number"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        numbers,
        ["RE-2026-000001", "RE-2026-000002"],
        "one bill per month, no gap from the held account"
    );
    assert!(bills(&c, &held).await.is_empty());
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    let held_events: Vec<&Value> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "de.telco.bill.held")
        .collect();
    assert_eq!(held_events.len(), 1, "held once, not every pass");
    assert_eq!(held_events[0]["data"]["code"], "bill.unknown-book");
    c.finish().await;
}

#[tokio::test]
async fn sealed_bills_are_immutable_hashed_and_their_events_carry_no_amounts() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = fibre(&c, "2026-10-01", BOOK).await;
    c.set_today(date!(2026 - 10 - 02)).await;
    let b = &bills(&c, &account).await[0];
    for sql in [
        "UPDATE bills SET gross = 0",
        "DELETE FROM bills",
        "UPDATE bill_charges SET amount = 0",
    ] {
        let err = sqlx::query(sql).execute(&c.pool).await.unwrap_err();
        assert_eq!(
            err.as_database_error()
                .and_then(sqlx::error::DatabaseError::code)
                .as_deref(),
            Some("42501"),
            "{sql}"
        );
    }
    let digest = <sha2::Sha256 as sha2::Digest>::digest(serde_json::to_vec(&b["content"]).unwrap());
    let hex: String = digest.iter().fold(String::new(), |mut s, x| {
        use std::fmt::Write as _;
        let _ = write!(s, "{x:02x}");
        s
    });
    assert_eq!(
        b["sha256"].as_str().unwrap(),
        hex,
        "the stored hash is reproducible from the content"
    );
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    let sealed = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "de.telco.bill.sealed")
        .unwrap();
    let mut keys: Vec<&str> = sealed["data"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["billing_account", "id", "kind", "number"]);
    c.finish().await;
}

#[tokio::test]
async fn price_books_are_listed() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, list) = c.call("GET", "/price-books", None).await;
    let refs: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["reference"].as_str().unwrap())
        .collect();
    assert_eq!(
        refs,
        [
            "example-api@2026-11",
            "example-business@2026-11",
            "example-fibre@2026-11",
            "example-mobile@2026-11"
        ]
    );
    c.finish().await;
}

async fn json_response(response: Result<reqwest::Response, reqwest::Error>) -> Value {
    response
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_classified_delivery_keeps_its_outcome_across_retries_and_sealing() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, sub) = fibre(&c, "2026-10-05", BOOK).await;
    let http = reqwest::Client::new();
    let key = format!("voice:{}", "e".repeat(64));
    let body = json!({"source":"switch-east","rows":[{"row":1,"subscription":sub,"id":key,
        "date":"2026-10-31","kind":"calls-mobile","quantity":61}]});
    let put = |id, body: &Value| {
        http.put(format!("{}/classified-voice-batches/{id}", c.billd_url))
            .bearer_auth("test-mediation-service-token")
            .json(body)
            .send()
    };
    let id = uuid::Uuid::new_v4();
    let (one, two) = tokio::join!(put(id, &body), put(id, &body));
    let first = json_response(one).await;
    assert_eq!(first, json_response(two).await);
    assert_eq!(first["rows"][0]["status"], "accepted");
    c.set_today(date!(2026 - 11 - 01)).await;
    let bills = bills(&c, &account).await;
    let bill = bills.last().unwrap();
    assert!(lines(bill).contains(&s("Anrufe in Mobilfunknetze (2 Min.)", "0.38")));
    let bill = bill["id"].as_str().unwrap();
    let facts_url = format!("{}/voice-invoice-facts/{bill}", c.billd_url);
    let facts = || {
        http.get(&facts_url)
            .bearer_auth("test-mediation-service-token")
            .send()
    };
    let sealed = json_response(facts().await).await;
    assert!(sealed["dispatched_on"].is_null());
    let row = &sealed["records"][0];
    assert_eq!(row["id"], key);
    assert_eq!(row["amount"], "0.38");
    assert_eq!(row["billed_units"], 120);
    assert_eq!(row["lines"].as_array().unwrap().len(), 1);
    let dispatch = format!("/invoice-dispatches/{bill}");
    let proof = json!({"dispatched_on":"2026-11-01","reference":"mail-receipt-42"});
    for _ in 0..2 {
        assert_eq!(
            c.call("PUT", &dispatch, Some(proof.clone())).await.0,
            StatusCode::NO_CONTENT
        );
    }
    assert_eq!(
        c.call(
            "PUT",
            &dispatch,
            Some(json!({"dispatched_on":"2026-11-01","reference":"other"}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let refreshed: Value = facts().await.unwrap().json().await.unwrap();
    assert_eq!(refreshed["dispatched_on"], "2026-11-01");
    let matched: Value = http
        .post(format!("{}/voice-invoice-facts/lookup", c.billd_url))
        .bearer_auth("test-mediation-service-token")
        .json(&json!({"ids":[key]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(matched["invoices"], json!([refreshed]));
    assert_eq!(
        first,
        put(id, &body).await.unwrap().json::<Value>().await.unwrap()
    );
    let duplicated: Value = put(uuid::Uuid::new_v4(), &body)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(duplicated["rows"][0]["status"], "duplicate");
    let mut changed = body.clone();
    changed["rows"][0]["quantity"] = json!(60);
    assert_eq!(
        put(id, &changed).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let conflict: Value = put(uuid::Uuid::new_v4(), &changed)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(conflict["rows"][0]["status"], "rejected");
    c.finish().await;
}

#[tokio::test]
async fn subscription_usage_tracks_month_pages_and_actual_invoice() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, sub) = fibre(&c, "2026-10-01", BOOK).await;
    let (_, _, other) = fibre(&c, "2026-10-01", BOOK).await;
    let path = format!("/subscriptions/{sub}/usage");
    for (token, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("east-switch-test-token"), StatusCode::FORBIDDEN),
        (Some("north-gateway-test-token"), StatusCode::FORBIDDEN),
    ] {
        assert_eq!(c.raw("GET", &path, None, token).await.0, status);
    }
    let (_, empty) = c.call("GET", &path, None).await;
    assert_eq!(empty, json!({"period":"2026-10","records":[],"next":null}));
    for (s, id, day, qty) in [
        (&sub, "a", "2026-10-01", 60),
        (&sub, "c", "2026-10-31", 120),
        (&sub, "b", "2026-11-01", 9_007_199_254_740_993),
        (&other, "b", "2026-10-15", 30),
    ] {
        assert_eq!(usage(&c, s, id, day, qty).await.0, StatusCode::OK);
    }
    let (_, first) = c.call("GET", &format!("{path}?limit=1"), None).await;
    assert_eq!(first["next"], "a");
    assert_eq!(first["records"][0]["bill_id"], Value::Null);
    let (_, second) = c
        .call("GET", &format!("{path}?limit=1&after=a"), None)
        .await;
    assert_eq!(second["records"][0]["id"], "c");
    assert_eq!(second["next"], Value::Null);
    c.set_today(date!(2026 - 11 - 01)).await;
    let (_, november) = c.call("GET", &path, None).await;
    assert_eq!(november["records"][0]["quantity"], "9007199254740993");
    let (_, october) = c.call("GET", &format!("{path}?period=2026-10"), None).await;
    let invoice = &october["records"][0]["bill_id"];
    assert!(invoice.is_string());
    assert!(
        bills(&c, &account)
            .await
            .iter()
            .any(|b| &b["id"] == invoice)
    );
    for query in [
        "period=2026-13",
        "period=2026-%2B1",
        "after=%00",
        "limit=0",
        "limit=101",
        "after=",
        "ignored=yes",
    ] {
        let (status, problem) = c.call("GET", &format!("{path}?{query}"), None).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(problem["code"], "request.invalid");
    }
    assert_eq!(
        c.call(
            "GET",
            "/subscriptions/00000000-0000-0000-0000-000000000000/usage",
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    c.finish().await;
}

#[tokio::test]
async fn a_replay_storage_failure_rolls_back_the_seal_and_number() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = fibre(&c, "2026-10-01", BOOK).await;
    let account = uuid::Uuid::parse_str(&account).unwrap();
    let seal = || {
        billd::billing::seal(
            &c.pool,
            &c.billd_state.books,
            &c.billd_state.issuer,
            account,
            "2026-10".parse().unwrap(),
            date!(2026 - 10 - 01),
        )
    };
    sqlx::query(
        "ALTER TABLE bill_replays ADD CONSTRAINT simulated_failure CHECK (false) NOT VALID",
    )
    .execute(&c.owner)
    .await
    .unwrap();
    assert!(seal().await.is_err());
    let remaining: (i64,i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM bills), (SELECT count(*) FROM bill_files), (SELECT count(*) FROM booking_drafts)")
        .fetch_one(&c.pool).await.unwrap();
    assert_eq!(remaining, (0, 0, 0));
    sqlx::query("ALTER TABLE bill_replays DROP CONSTRAINT simulated_failure")
        .execute(&c.owner)
        .await
        .unwrap();
    assert!(
        matches!(seal().await.unwrap(), billd::billing::Sealed::Bill {number,..} if number == "RE-2026-000001")
    );
    assert_eq!(seal().await.unwrap(), billd::billing::Sealed::AlreadyBilled);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM bill_replays")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    c.finish().await;
}

#[tokio::test]
async fn sealed_bill_evidence_and_replays_stay_bound_to_the_original_account() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use std::sync::Arc;
    use telco_service::auth::{Key, Keys, Role};
    use tower::ServiceExt;
    use uuid::Uuid;

    let c = ctx!(date!(2026 - 11 - 01));
    let (account, _, _) = fibre(&c, "2026-11-01", BOOK).await;
    c.set_today(date!(2026 - 12 - 01)).await;
    let sealed = bills(&c, &account).await;
    let bill = sealed.last().unwrap();
    let path = format!("/billing-accounts/{account}/agent-evidence");
    let input = json!({"kind":"bill","bill":bill["id"]});
    let request = || {
        Request::builder()
            .method("POST")
            .uri(&path)
            .header("authorization", format!("Bearer {}", common::TOKEN))
            .header("content-type", "application/json")
            .header("idempotency-key", "first-bill")
            .body(Body::from(input.to_string()))
            .unwrap()
    };
    let router = |owner| {
        let keys = Keys(Arc::new(vec![Key {
            name: "portal".into(),
            role: Role::Customer(owner),
            secret: common::TOKEN.into(),
            scope: telco_service::filter::Scope::ALL,
        }]));
        billd::router(c.billd_state.clone(), keys, None)
    };
    let original = router(account.parse().unwrap());
    let first = original.clone().oneshot(request()).await.unwrap();
    assert_eq!(first.status(), 201);
    assert_eq!(first.headers()["cache-control"], "private, no-store");
    let data = first.into_body().collect().await.unwrap().to_bytes();
    let evidence: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(evidence["source"]["bill"], bill["id"]);
    assert_eq!(evidence["source"]["sha256"], bill["sha256"]);
    let facts = evidence["facts"].as_array().unwrap();
    assert!(facts.contains(&json!({"field":"total","value":bill["gross"],"unit":"eur"})));
    let replay = original.oneshot(request()).await.unwrap();
    assert_eq!(replay.headers()["idempotent-replayed"], "true");
    assert_eq!(replay.headers()["cache-control"], "private, no-store");
    assert_eq!(replay.into_body().collect().await.unwrap().to_bytes(), data);

    let rotated = router(Uuid::now_v7()).oneshot(request()).await.unwrap();
    assert_eq!(rotated.status(), 422);
    let body = rotated.into_body().collect().await.unwrap().to_bytes();
    let problem: Value = serde_json::from_slice(&body).unwrap();
    assert!(problem.get("facts").is_none());
    let (_, other, _) = c.signup().await;
    let other_path = format!("/billing-accounts/{other}");
    let (status, _) = c
        .call("POST", &format!("{other_path}/agent-evidence"), Some(input))
        .await;
    assert_eq!(status, 404);
    let contact = Uuid::now_v7();
    let (status, _) = c
        .call(
            "PUT",
            &format!("/agent/contacts/{contact}"),
            Some(json!({"account":other})),
        )
        .await;
    assert_eq!(status, 204);
    let forged = json!({"contact_id":contact,"evidence":evidence["id"],"claims":[facts[0]]});
    let (status, _) = c
        .call("POST", &format!("{other_path}/agent-answers"), Some(forged))
        .await;
    assert_eq!(status, 404);
    c.finish().await;
}

#[tokio::test]
async fn compare_net_bills_with_tax_only_offsets_and_unbalanced_totals() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, account, _) = c.signup().await;
    let account = uuid::Uuid::parse_str(&account).unwrap();
    let mut ids = Vec::new();
    for (month, net, vat, gross, items) in [
        (1, "10.00", "1.90", "11.90", vec![("base", "10.00")]),
        (2, "10.00", "1.60", "11.60", vec![("base", "10.00")]),
        (
            3,
            "10.00",
            "1.60",
            "11.60",
            vec![("base", "7.00"), ("router", "3.00")],
        ),
        (4, "11.00", "1.60", "12.60", vec![("base", "10.00")]),
        (5, "11.00", "1.60", "12.60", vec![("base", "10.00")]),
        (6, "10.00", "1.60", "11.60", vec![("base", "10.00")]),
        (7, "10.00", "1.90", "11.90", vec![("base", "10.00")]),
        (8, "10.00", "1.90", "11.90", vec![("base", "10.00")]),
    ] {
        let id = uuid::Uuid::now_v7();
        let lines: Vec<_> = items
            .into_iter()
            .map(|(item, amount)| {
                json!({"kind": "recurring", "item": item, "label": item, "amount": amount, "charges": []})
            })
            .collect();
        let sealed_vat = if month == 8 { "1.80" } else { vat };
        let content = json!({
            "totals": {"lines": lines, "prices": "net", "net": net, "vat": sealed_vat, "gross": gross},
            "charges": []
        });
        sqlx::query(
            "INSERT INTO bills(id,billing_account_id,period,number,kind,sealed_on,prices,net,vat,gross,content,sha256)
             VALUES ($1,$2,make_date(2025,$3,1),$4,'invoice',make_date(2025,$3,1),'net',
                     $5::text::numeric,$6::text::numeric,$7::text::numeric,$8,repeat('a',64))"
        )
        .bind(id)
        .bind(account)
        .bind(month)
        .bind(format!("NET-{month}"))
        .bind(net)
        .bind(vat)
        .bind(gross)
        .bind(content)
        .execute(&c.owner)
        .await
        .unwrap();
        sqlx::query("INSERT INTO bill_replays (bill_id,facts) VALUES ($1,$2)")
            .bind(id)
            .bind(json!({"books":{(BOOK):"sample"}}))
            .execute(&c.owner)
            .await
            .unwrap();
        ids.push(id);
    }
    let get = |i: usize| format!("/bills/{}/comparison", ids[i]);
    let (status, tax) = c.call("GET", &get(1), None).await;
    assert_eq!(status, StatusCode::OK, "{tax}");
    assert_eq!(tax["changes"], json!([]));
    assert_eq!(
        tax["reconciliation"],
        json!({"previous_gross":"11.90","current_gross":"11.60","position_delta":"0.00","additional_vat_delta":"-0.30"})
    );
    let (_, offset) = c.call("GET", &get(2), None).await;
    assert_eq!(offset["gross_delta"], "0.00");
    assert_eq!(offset["changes"].as_array().unwrap().len(), 2);
    assert_eq!(offset["changes"][0]["delta"], "-3.00");
    assert_eq!(offset["changes"][1]["delta"], "3.00");
    // Facts that cannot be recomputed never yield a cause.
    assert_eq!(offset["changes"][0]["cause"], "open");
    let (_, tax_increase) = c.call("GET", &get(6), None).await;
    assert_eq!(tax_increase["gross_delta"], "0.30");
    assert_eq!(
        tax_increase["reconciliation"]["additional_vat_delta"],
        "0.30"
    );
    assert_eq!(tax_increase["changes"], json!([]));
    for i in [4, 7] {
        let (_, broken) = c.call("GET", &get(i), None).await;
        assert_eq!(broken["refusal"], "totals");
        assert!(broken["gross_delta"].is_null() && broken["reconciliation"].is_null());
        assert_eq!(broken["changes"], json!([]));
    }
    c.finish().await;
}

#[tokio::test]
async fn dispatch_snapshot_covers_the_seal_month_and_matches_the_sender() {
    let c = ctx!(date!(2026 - 12 - 03));
    let (_, account, _) = c.signup().await;
    let account = uuid::Uuid::parse_str(&account).unwrap();
    let original = uuid::Uuid::now_v7();
    let final_bill = uuid::Uuid::now_v7();
    let credit = uuid::Uuid::now_v7();
    for (id, kind, period, seal, cites) in [
        (
            original,
            "invoice",
            date!(2026 - 10 - 01),
            date!(2026 - 11 - 01),
            None,
        ),
        (
            final_bill,
            "final",
            date!(2026 - 11 - 01),
            date!(2026 - 11 - 30),
            None,
        ),
        (
            credit,
            "credit-note",
            date!(2026 - 10 - 01),
            date!(2026 - 11 - 30),
            Some(original),
        ),
        (
            uuid::Uuid::now_v7(),
            "invoice",
            date!(2026 - 12 - 01),
            date!(2026 - 12 - 01),
            None,
        ),
    ] {
        sqlx::query("INSERT INTO bills (id,billing_account_id,period,number,kind,sealed_on,cites,reason,prices,net,vat,gross,content,sha256)
            VALUES ($1,$2,$3,$1::text,$4,$5,$6,'Korrektur','gross',0,0,0,'{}',repeat('a',64))")
            .bind(id).bind(account).bind(period).bind(kind).bind(seal).bind(cites).execute(&c.owner).await.unwrap();
    }
    let path = "/invoice-dispatches?seal_month=2026-11";
    for (token, expected) in [
        (None, StatusCode::UNAUTHORIZED),
        (
            Some(telco_service::testing::BI_TOKEN),
            StatusCode::FORBIDDEN,
        ),
    ] {
        for method in ["GET", "HEAD"] {
            let (status, body) = c.raw(method, path, None, token).await;
            assert_eq!(status, expected, "{method} {body}");
            assert!(body.get("invoices").is_none());
        }
    }
    let (status, first) = c.call("GET", path, None).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["eligible_count"], 2);
    assert_eq!(first["excluded_credit_count"], 1);
    assert!(
        first["invoices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["proof"].is_null())
    );
    let mut rows = Vec::new();
    for bill in [original, final_bill] {
        let proof = json!({"reference":bill.to_string(),"dispatched_on":"2026-12-01"});
        assert_eq!(
            c.call("PUT", &format!("/invoice-dispatches/{bill}"), Some(proof))
                .await
                .0,
            StatusCode::NO_CONTENT
        );
        rows.push(json!({"bill":bill,"outcome":"sent","reference":bill.to_string(),"dispatched_on":"2026-12-01"}));
    }
    assert_dispatch_review(&c, path, &first["estate"], rows).await;
    let (_, open) = c
        .call("GET", "/invoice-dispatches?seal_month=2026-12", None)
        .await;
    assert_eq!(open["code"], "dispatch.month-open");
    sqlx::query("INSERT INTO bills (id,billing_account_id,period,number,kind,sealed_on,prices,net,vat,gross,content,sha256)
        SELECT gen_random_uuid(),$1,(date '3000-01-01'+ n * interval '1 month')::date,'D-'||n,'invoice',date '2026-11-15','gross',0,0,0,'{}',repeat('a',64) FROM generate_series(1,9999) n")
        .bind(account).execute(&c.owner).await.unwrap();
    let (_, over) = c.call("GET", path, None).await;
    assert_eq!(over["code"], "dispatch.scope-limit");
    assert!(over.get("invoices").is_none());
    c.finish().await;
}

async fn assert_dispatch_review(c: &common::Ctx, path: &str, estate: &Value, rows: Vec<Value>) {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    use tower::ServiceExt;
    let response = c
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header("authorization", format!("Bearer {}", common::TOKEN))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let etag = response.headers()["etag"].clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let mut digest = String::new();
    for b in Sha256::digest(&bytes) {
        write!(digest, "{b:02x}").unwrap();
    }
    assert_eq!(etag.to_str().unwrap(), format!("\"{digest}\""));
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("snapshot");
    let sender = dir.path().join("sender");
    std::fs::write(&snapshot, bytes).unwrap();
    std::fs::write(&sender,json!({"format":"telco.dispatch-sender.v1","estate":estate,"seal_month":"2026-11","extracted_on":"2026-12-03","rows":rows}).to_string()).unwrap();
    let review =
        serde_json::to_value(telco::dispatch::review(&snapshot, &sender).unwrap()).unwrap();
    assert_eq!(review["matched_count"], 2);
    assert_eq!(review["snapshot_sha256"], digest);
}
