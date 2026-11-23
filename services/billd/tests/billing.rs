//! Bills end to end: sealing on the test clock, corrections, the open bill, the final bill,
//! credit notes, usage, gapless numbers and the ledger.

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
    let (account, contract, _) = fibre(&c, "2026-10-01", BOOK).await;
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
    let unbalanced = json!({ "key": "RE-2099-000001", "date": "2030-01-01", "kind": "invoice", "reference": "RE-2099-000001", "sha256": "0".repeat(64),
        "postings": [{ "account": "Assets:Receivables:Atest", "side": "debit", "amount": "1.00" }] });
    sqlx::query("INSERT INTO booking_drafts (id, bill_id, entry, created_on) VALUES ($1, $2, $3, '2026-10-01')")
        .bind(uuid::Uuid::now_v7())
        .bind(bill)
        .bind(&unbalanced)
        .execute(&c.pool)
        .await
        .unwrap();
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
            "example-business@2026-11",
            "example-fibre@2026-11",
            "example-mobile@2026-11"
        ]
    );
    c.finish().await;
}
