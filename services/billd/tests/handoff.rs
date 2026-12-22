//! What billd hands to the account system, how it survives one that is down, refuses or
//! loses its answer, and what the Desk can do about it.
mod common;

use axum::http::StatusCode;
use billd::handoff::CHARGE;
use common::accounts::{Mood, Schemas, amount, cents, profile};
use common::{Ctx, wallet};
use serde_json::{Value, json};
use time::macros::date;

const BOOK: &str = "example-fibre@2026-11";

#[test]
fn the_schemas_accept_the_examples_and_refuse_the_invalid_ones() {
    let schemas = Schemas::load();
    let mut passed = Vec::new();
    for (name, validator) in [
        ("rated-charge@1", &schemas.charge),
        ("bill-section@1", &schemas.section),
        ("account-holder@1", &schemas.holder),
        ("payment-outcome@1", &schemas.outcome),
    ] {
        let example = profile(&format!("{name}.example.json"));
        assert!(validator.is_valid(&example), "{name}");
        for case in profile(&format!("{name}.invalid.json")).as_array().unwrap() {
            let mut broken = example.clone();
            for (field, value) in case["set"].as_object().into_iter().flatten() {
                broken[field] = value.clone();
            }
            for field in case["drop"].as_array().into_iter().flatten() {
                broken
                    .as_object_mut()
                    .unwrap()
                    .remove(field.as_str().unwrap());
            }
            if validator.is_valid(&broken) {
                passed.push(case["why"].as_str().unwrap().to_owned());
            }
        }
    }
    // What a schema cannot say, the stack checks in code; the receiver below does too.
    assert_eq!(
        passed,
        [
            "scale disagrees with the decimal",
            "reversed period",
            "a unit price whose scale disagrees"
        ]
    );
}

/// What the customer pays: a consumer's lines are end prices, so their sum.
fn pays(batch: &[Value]) -> i64 {
    batch
        .iter()
        .filter(|e| e["dataschema"] == CHARGE.1)
        .map(|e| cents(&e["data"]["gross_amount"]["value"]))
        .sum()
}

/// Account, contract and subscription of a fibre customer active from `active`.
async fn fibre(c: &Ctx, active: &str) -> (String, String, String) {
    let (_, account, contract) = c.signup().await;
    ok(
        c,
        "POST",
        &format!("/contracts/{contract}/approval"),
        json!({"approved_on": "2026-10-01"}),
    )
    .await;
    let sub = ok(
        c,
        "POST",
        &format!("/contracts/{contract}/subscriptions"),
        json!({"product": "Glasfaser", "plan": "glasfaser-1000", "book_version": BOOK}),
    )
    .await;
    let sub = sub["id"].as_str().unwrap().to_owned();
    ok(
        c,
        "POST",
        &format!("/subscriptions/{sub}/activation"),
        json!({"on": active}),
    )
    .await;
    (account, contract, sub)
}

async fn ok(c: &Ctx, method: &str, path: &str, body: Value) -> Value {
    let (status, v) = c.call(method, path, Some(body)).await;
    assert!(status.is_success(), "{path}: {status} {v}");
    v
}

async fn get(c: &Ctx, path: &str) -> Value {
    let (status, v) = c.call("GET", path, None).await;
    assert_eq!(status, StatusCode::OK, "{path}: {v}");
    v
}

async fn bills(c: &Ctx, account: &str) -> Vec<Value> {
    let v = get(c, &format!("/billing-accounts/{account}/bills")).await;
    v.as_array().unwrap().clone()
}

async fn change_plan(c: &Ctx, sub: &str, from: &str) {
    ok(
        c,
        "POST",
        &format!("/subscriptions/{sub}/plan-change"),
        json!({"plan": "glasfaser-2000", "book_version": BOOK, "from": from}),
    )
    .await;
}

fn number(bill: &Value) -> &str {
    bill["number"].as_str().unwrap()
}

#[tokio::test]
async fn a_closed_month_reaches_the_system_that_invoices_it() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, _, sub) = fibre(&c, "2026-10-05").await;
    c.set_today(date!(2026 - 10 - 05)).await;
    ok(&c, "POST", "/usage", json!({"records": [{"subscription": sub, "id": "c1", "kind": "calls-mobile", "date": "2026-10-12", "quantity": 754}]})).await;
    let report = c.set_today(date!(2026 - 11 - 01)).await;
    assert_eq!(
        (
            &report["passes"]["sealed"],
            &report["passes"]["handed_over"]
        ),
        (&json!(1), &json!(1)),
        "{report}"
    );
    assert_eq!(accounts.references(), ["UE-2026-000001", "UE-2026-000002"]);

    let b = bills(&c, &account).await;
    assert_eq!(
        (number(&b[0]), &b[0]["gross"]),
        ("UE-2026-000001", &json!("96.10"))
    );
    for bill in &b {
        let id = bill["id"].as_str().unwrap();
        let h = get(&c, &format!("/bills/{id}/handoff")).await;
        assert_eq!(
            (&h["state"], &h["accepted_on"], &h["attempts"]),
            (&json!("accepted"), &bill["sealed_on"], &json!(1))
        );
        assert_eq!(
            cents(&h["gross"]),
            pays(&accounts.batch(number(bill))),
            "as announced"
        );
        assert_eq!(
            (&h["difference"], &h["net"], &h["vat"], &h["gross"]),
            (&json!("0.00"), &bill["net"], &bill["vat"], &bill["gross"]),
            "to the cent"
        );

        let explained = c
            .call("GET", &format!("/bills/{id}/explanation"), None)
            .await;
        assert_eq!(explained.0, StatusCode::OK);
    }
    assert_eq!(get(&c, "/handoffs").await["items"], json!([]));
    // telco's own feed says that a month was closed, and nothing about money.
    let events = get(&c, "/events").await;
    let of = |t: &str| {
        let all = events["events"].as_array().unwrap().iter();
        all.filter(|e| e["type"] == t).cloned().collect::<Vec<_>>()
    };
    assert_eq!(of("de.telco.bill.sealed").len(), 2);
    let said = &of("de.telco.bill.sealed")[0]["data"];
    let mut fields: Vec<&String> = said.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(
        fields,
        ["billing_account", "id", "kind", "number"],
        "{said}"
    );
    c.finish().await;
}

#[tokio::test]
async fn the_batch_states_the_contract_once_and_each_line_with_its_account() {
    let Some(c) = common::ctx(date!(2026 - 10 - 05)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, contract, _) = fibre(&c, "2026-10-05").await;
    c.set_today(date!(2026 - 10 - 31)).await;
    let first = accounts.batch("UE-2026-000001");
    let section = &first[0]["data"];
    assert_eq!(
        (&section["key"], &section["contract"]),
        (
            &json!("telekom"),
            &json!(format!("telco:contract/{contract}"))
        )
    );
    assert!(
        section["facts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "mindestlaufzeit" && f["value"] == "30.09.2028"),
        "{section}"
    );
    let text = section.to_string();
    assert!(
        text.contains("§ 4 TKTransparenzV") && text.contains("Einwendungen erheben"),
        "{text}"
    );
    assert!(text.contains("spätestens am 31.08.2028"), "{text}");
    for once in [
        "Vertragsbeginn",
        "Mindestvertragslaufzeit bis",
        "Kündigungsfrist",
    ] {
        assert_eq!(text.matches(once).count(), 1, "{once} in {text}");
    }
    let discount = first
        .iter()
        .find(|e| {
            e["data"]["description"]
                .as_str()
                .is_some_and(|d| d.starts_with("Aktionsrabatt"))
        })
        .unwrap();
    assert!(
        discount["data"]["gross_amount"]["value"]
            .as_str()
            .unwrap()
            .starts_with('-')
    );
    assert!(
        first
            .iter()
            .skip(1)
            .all(|e| e["data"]["account"] == json!(account))
    );

    c.finish().await;
}

#[tokio::test]
async fn a_correction_cancels_the_line_the_customer_was_billed() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, contract, sub) = fibre(&c, "2026-10-05").await;
    c.set_today(date!(2026 - 11 - 01)).await;
    change_plan(&c, &sub, "2026-11-16").await;
    c.set_today(date!(2026 - 12 - 01)).await;
    let b = bills(&c, &account).await;
    let corrected = accounts.batch(number(&b[2]));
    let cancelled: Vec<&Value> = corrected
        .iter()
        .map(|e| &e["data"])
        .filter(|d| {
            d["description"]
                .as_str()
                .is_some_and(|t| t.starts_with("Storno: "))
        })
        .collect();
    assert_eq!(cancelled.len(), 2, "the plan and its discount");
    for d in cancelled {
        let billed = accounts.charges.lock().unwrap()[d["corrects"].as_str().unwrap()].clone();
        assert_eq!(
            cents(&amount(d)["value"]),
            -cents(&amount(&billed)["value"])
        );
        assert_eq!(d["service_period"], billed["service_period"]);
        assert!(d["corrects"].as_str().unwrap().starts_with(number(&b[1])));
    }
    // A late termination: the last month only credits unused days, so the customer gets money.
    c.set_today(date!(2028 - 12 - 02)).await;
    ok(
        &c,
        "POST",
        &format!("/contracts/{contract}/termination"),
        json!({"received_on": "2028-08-15", "requested_on": "2028-12-15"}),
    )
    .await;
    c.set_today(date!(2029 - 01 - 02)).await;
    let b = bills(&c, &account).await;
    let last = b.last().unwrap();
    assert_eq!(last["kind"], "final");
    assert!(pays(&accounts.batch(number(last))) < 0);
    let (mut price, mut paid) = (0, 0);
    for bill in &b {
        price += cents(&bill["gross"]);
        paid += pays(&accounts.batch(number(bill)));
        assert_eq!(price, paid);
    }
    assert_eq!(accounts.references().len(), b.len(), "each month once");
    c.finish().await;
}

#[tokio::test]
async fn nothing_is_lost_or_doubled_on_the_way() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, _, _) = fibre(&c, "2026-10-05").await;
    fibre(&c, "2026-10-01").await;

    // Down: the months close all the same, and finance sees that something is open.
    accounts.set(Mood::Down);
    let report = c.set_today(date!(2026 - 11 - 01)).await;
    assert_eq!(
        (
            &report["passes"]["sealed"],
            &report["passes"]["handed_over"]
        ),
        (&json!(4), &json!(0))
    );
    assert_eq!(bills(&c, &account).await.len(), 2);
    let waiting = c.waiting().await;
    assert_eq!(waiting.len(), 4);
    let tried = |n: i64| {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM handoffs WHERE attempts = $1").bind(n)
    };
    assert_eq!(
        tried(1).fetch_one(&c.pool).await.unwrap(),
        1,
        "one try finds out"
    );
    assert!(
        waiting.iter().all(|h| h["blocked"] == true),
        "first the receiver must know whose account it is"
    );
    c.set_today(date!(2026 - 11 - 02)).await;
    assert_eq!(
        tried(1).fetch_one(&c.pool).await.unwrap(),
        2,
        "the next pass tries the other account"
    );

    // The answer is lost: the same batch comes again under the same id.
    accounts.set(Mood::LosesTheAnswer);
    let report = c.set_today(date!(2026 - 11 - 03)).await;
    assert_eq!(report["passes"]["handed_over"], 0);
    let once = accounts.references();
    assert_eq!(
        once.len(),
        2,
        "one per account, because the next one waits for it: {once:?}"
    );
    accounts.set(Mood::Accepts);
    let report = c.set_today(date!(2026 - 11 - 04)).await;
    assert_eq!(report["passes"]["handed_over"], 4);
    let all = accounts.references();
    assert_eq!(all.iter().filter(|x| **x == once[0]).count(), 2);
    let copies: Vec<Vec<Value>> = accounts
        .deliveries
        .lock()
        .unwrap()
        .iter()
        .filter(|(id, _)| *id == once[0])
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(copies[0], copies[1], "byte for byte the same events");

    c.finish().await;
}

#[tokio::test]
async fn a_refused_handover_waits_for_a_clerk_and_holds_back_the_next() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, _, _) = fibre(&c, "2026-10-05").await;
    let (other, _, _) = fibre(&c, "2026-10-01").await;
    c.set_today(date!(2026 - 11 - 01)).await;
    accounts.set(Mood::Refuses);
    let report = c.set_today(date!(2026 - 12 - 01)).await;
    assert_eq!(report["passes"]["refused"], 2);
    accounts.set(Mood::Accepts);
    let report = c.set_today(date!(2027 - 01 - 01)).await;
    assert_eq!(
        report["passes"]["handed_over"], 0,
        "January waits behind December"
    );
    let stuck = c.waiting().await;
    let refused = stuck
        .iter()
        .find(|h| h["state"] == "refused" && h["billing_account"] == json!(account))
        .unwrap();
    assert_eq!(
        refused["reason"],
        "Antwort 422: Das Konto hat keinen Empfänger."
    );
    let retry = format!("/handoffs/{}/retry", refused["id"].as_str().unwrap());
    let (status, _) = c
        .raw(
            "POST",
            &retry,
            None,
            Some(telco_service::testing::CRM_TOKEN),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, h) = c.call("POST", &retry, None).await;
    assert_eq!(
        (status, &h["state"], &h["attempts"]),
        (StatusCode::OK, &json!("accepted"), &json!(2)),
        "{h}"
    );
    let left = c.waiting().await;
    assert!(
        left.iter().all(|h| h["billing_account"] == json!(other)),
        "its January followed: {left:?}"
    );
    let (status, problem) = c.call("POST", &retry, None).await;
    assert_eq!(
        (status, &problem["code"]),
        (StatusCode::CONFLICT, &json!("handoff.accepted"))
    );
    let unknown = format!("/handoffs/{}/retry", uuid::Uuid::now_v7());
    assert_eq!(
        c.call("POST", &unknown, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.call("GET", "/handoffs?after=-1", None).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // A conflict the receiver calls passing is tried again, however often; any other is a
    // clerk's at once.
    accounts.set(Mood::IsBusy);
    let conflict = format!("/handoffs/{}/retry", left[0]["id"].as_str().unwrap());
    let (_, h) = c.call("POST", &conflict, None).await;
    assert_eq!(
        (&h["state"], &h["reason"]),
        (&json!("waiting"), &json!("Antwort 409"))
    );
    for day in [
        date!(2027 - 01 - 02),
        date!(2027 - 01 - 03),
        date!(2027 - 01 - 04),
    ] {
        let report = c.set_today(day).await;
        assert_eq!(report["passes"]["refused"], 0);
    }
    accounts.set(Mood::Conflicts);
    let report = c.set_today(date!(2027 - 01 - 05)).await;
    assert_eq!(report["passes"]["refused"], 1);

    // What was sent cannot be changed, deleted or sent twice.
    for sql in [
        "UPDATE handoffs SET gross = 0 WHERE state <> 'accepted'",
        "UPDATE handoffs SET state = 'waiting', accepted_on = NULL WHERE state = 'accepted'",
        "DELETE FROM handoffs",
    ] {
        assert!(sqlx::query(sql).execute(&c.pool).await.is_err(), "{sql}");
    }
    c.finish().await;
}

#[tokio::test]
async fn the_receiver_learns_whose_account_it_is_and_of_every_change() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, contract, _) = fibre(&c, "2026-10-05").await;
    let (other, _, _) = fibre(&c, "2026-10-05").await;
    c.set_today(date!(2026 - 11 - 01)).await;
    let stated = |a: &str| accounts.holders.lock().unwrap()[a].clone();
    let first = stated(&account);
    assert_eq!(first.len(), 1, "{first:?}");
    let s = &first[0];
    assert_eq!(
        s["contracts"],
        json!([format!("telco:contract/{contract}")])
    );
    assert_eq!(s["holder"], format!("telco:holder/{account}"));
    assert_eq!(s["party"]["kind"], "individual");
    assert_eq!(s["valid_from"], "2026-11-01");
    // The whole name as telco keeps it, never split into parts it does not know.
    assert!(s["party"]["family_name"].is_null() && s["party"]["given_name"].is_null());
    let name = s["party"]["full_name"].as_str().unwrap().to_owned();
    let street = s["postal_address"]["street"].as_str().unwrap().to_owned();
    assert!(!name.is_empty() && !street.is_empty());

    // The queue is kept for years: neither it nor a refusal holds the name or address.
    let kept: Vec<String> =
        sqlx::query_scalar("SELECT h::text FROM handoffs h WHERE kind = 'holder'")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert!(
        kept.iter()
            .all(|k| !k.contains(&name) && !k.contains(&street)),
        "{kept:?}"
    );

    // A move is a statement of its own, from that day. The other account says nothing.
    c.set_today(date!(2026 - 11 - 10)).await;
    let customer: uuid::Uuid = sqlx::query_scalar("SELECT customer_id FROM accounts WHERE id = $1")
        .bind(account.parse::<uuid::Uuid>().unwrap())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    ok(
        &c,
        "POST",
        &format!("/customers/{customer}/address"),
        json!({"street": "Neue Gasse 7", "postcode": "80331", "city": "München", "from": "2026-11-10"}),
    )
    .await;
    accounts.set(Mood::Refuses);
    let report = c.set_today(date!(2026 - 11 - 11)).await;
    assert_eq!(report["passes"]["refused"], 1, "{report}");
    let page = get(&c, "/handoffs").await;
    let refused = &page["items"][0];
    assert_eq!(
        (&refused["kind"], &refused["reason"]),
        (&json!("holder"), &json!("Antwort 422: Unzulässiger Text")),
        "the reason does not repeat the name"
    );
    accounts.set(Mood::Accepts);
    let retry = format!("/handoffs/{}/retry", refused["id"].as_str().unwrap());
    let (_, h) = c.call("POST", &retry, None).await;
    assert_eq!(h["state"], "accepted", "{h}");
    let moved = stated(&account);
    assert_eq!(moved.len(), 2);
    assert_eq!(moved[1]["postal_address"]["street"], "Neue Gasse 7");
    assert_eq!(moved[1]["valid_from"], "2026-11-11");
    assert_ne!(moved[0]["client_reference"], moved[1]["client_reference"]);
    assert_eq!(stated(&other).len(), 1, "nothing changed there");

    // Refused again, and this time put right in the contract system: nobody retries.
    let elsewhere = |street: &str| json!({"street": street, "postcode": "80331", "city": "München", "from": "2026-11-11"});
    let address = format!("/customers/{customer}/address");
    ok(&c, "POST", &address, elsewhere("??")).await;
    accounts.set(Mood::Refuses);
    let report = c.set_today(date!(2026 - 11 - 12)).await;
    assert_eq!(report["passes"]["refused"], 1, "{report}");
    ok(&c, "POST", &address, elsewhere("Neue Gasse 9")).await;
    accounts.set(Mood::Accepts);
    c.set_today(date!(2026 - 11 - 13)).await;
    let now = stated(&account);
    assert_eq!(
        now.last().unwrap()["postal_address"]["street"],
        "Neue Gasse 9"
    );
    assert_eq!(now.len(), 3, "the refused one is dropped, not sent late");
    assert_eq!(get(&c, "/handoffs").await["items"], json!([]));
    by_email(&c, &account).await;

    // An erased customer is not stated any more, and what waits behind goes on.
    sqlx::query("UPDATE accounts SET name = '', street = '', postcode = '', city = '', source_event = 'erased' WHERE id = $1")
        .bind(other.parse::<uuid::Uuid>().unwrap())
        .execute(&c.pool)
        .await
        .unwrap();
    let report = c.set_today(date!(2026 - 12 - 01)).await;
    assert_eq!(report["passes"]["refused"], 0, "{report}");
    assert_eq!(stated(&other).len(), 1);
    c.finish().await;
}

/// Invoices by e-mail from the day the address was given: that day is the consent.
async fn by_email(c: &Ctx, account: &str) {
    c.set_today(date!(2026 - 11 - 20)).await;
    let path = format!("/billing-accounts/{account}/invoice-email");
    ok(
        c,
        "POST",
        &path,
        json!({"invoice_email": "erika@example.org"}),
    )
    .await;
    c.set_today(date!(2026 - 11 - 21)).await;
    let last = c.accounts.holders.lock().unwrap()[account]
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        (&last["delivery"], &last["contact"]["email"]),
        (
            &json!({"channel": "email", "consented_on": "2026-11-20"}),
            &json!("erika@example.org")
        ),
        "{last}"
    );
}

/// Without an account system, as in development, months close and wait; none is lost.
#[tokio::test]
async fn months_wait_until_an_account_system_is_connected() {
    let Some(mut c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let connected = c.app.clone();
    c.disconnect();
    let (account, _, _) = fibre(&c, "2026-10-05").await;
    c.set_today(date!(2026 - 11 - 01)).await;
    assert_eq!(bills(&c, &account).await.len(), 2);
    let page = get(&c, "/handoffs").await;
    assert_eq!(page["connected"], false);
    assert_eq!(c.waiting().await.len(), 2);
    assert!(accounts.references().is_empty());
    c.app = connected;
    let report = c.set_today(date!(2026 - 11 - 02)).await;
    assert_eq!(report["passes"]["handed_over"], 2, "{report}");
    let page = get(&c, "/handoffs").await;
    assert_eq!(
        (&page["connected"], &page["items"]),
        (&json!(true), &json!([]))
    );
    c.finish().await;
}

/// What the customer pays for `lines` with VAT, in cents.
fn price(lines: &[Value]) -> i64 {
    lines.iter().map(|l| cents(&amount(l)["value"])).sum()
}

/// Use the balance has paid reaches the account system once the month is over: exactly
/// what was paid, later differences alone, and never what the operator absorbed.
#[tokio::test]
async fn what_the_prepaid_balance_paid_is_handed_over_once() {
    let Some(c) = common::ctx(date!(2026 - 11 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, sub) = c.mobile_subscription().await;
    c.set_today(date!(2026 - 11 - 04)).await;
    ok(
        &c,
        "POST",
        "/prepaid/enrollments",
        json!({"account": account, "subscriptions": [sub], "cap_cents": 500}),
    )
    .await;
    wallet::deliver(&c).await;
    wallet::fund(&c, &account).await;
    let use_data = async |id: &str, day: &str, bytes: u64| {
        ok(
            &c,
            "POST",
            "/usage",
            json!({"records": [{"subscription": sub, "id": id,
            "kind": "data", "quantity": bytes, "date": day}]}),
        )
        .await;
        wallet::deliver(&c).await;
    };
    use_data("included", "2026-11-04", 25_000_000_000).await;
    use_data("over", "2026-11-04", 1_600_000_000).await;
    assert_eq!(wallet::wallet(&c, &account).await["available_cents"], 1680);
    let of = |month: &str| accounts.lines(&account, &format!("guthaben/{account}/{month}/"));
    assert!(of("2026-11").is_empty(), "the month is not over");

    c.set_today(date!(2026 - 12 - 01)).await;
    let first = of("2026-11");
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0]["gross_amount"]["value"], "3.20");
    // The balance is a contract of its own there: a top-up pays its use and no fee.
    assert_eq!(
        (&first[0]["source_reference"], &first[0]["section"]),
        (
            &json!(format!("telco:prepaid/{account}")),
            &json!("guthaben")
        )
    );
    assert_eq!(first[0]["service_period"]["to"], "2026-11-30");
    c.set_today(date!(2026 - 12 - 02)).await;
    assert_eq!(of("2026-11"), first, "nothing new, nothing sent");

    // Late use up to the cap: the difference, and only what the balance paid.
    use_data("late", "2026-11-03", 1_200_000_000).await;
    let w = wallet::wallet(&c, &account).await;
    assert_eq!(w["available_cents"], 1500);
    accounts.set(Mood::LosesTheAnswer);
    c.set_today(date!(2026 - 12 - 03)).await;
    accounts.set(Mood::Accepts);
    c.set_today(date!(2026 - 12 - 04)).await;
    let both = of("2026-11");
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(
        price(&both),
        500,
        "5,00 € in all; the rest is the operator's"
    );

    // The plan changes for the whole month: what was paid too much comes back.
    ok(
        &c,
        "POST",
        &format!("/subscriptions/{sub}/plan-change"),
        json!({"from": "2026-11-04", "plan": "smart-25", "book_version": "example-mobile@2026-11"}),
    )
    .await;
    wallet::deliver(&c).await;
    c.set_today(date!(2026 - 12 - 05)).await;
    let spent = 2000
        - wallet::wallet(&c, &account).await["available_cents"]
            .as_i64()
            .unwrap();
    assert_eq!(price(&of("2026-11")), spent);
    assert!(c.waiting().await.is_empty());
    c.finish().await;
}

/// The reference goes out at once, not at the next pass: the customer may pay right away.
async fn at_once(c: &Ctx, rf: &str) {
    let known = || {
        c.accounts
            .payment_references
            .lock()
            .unwrap()
            .contains_key(rf)
    };
    assert!(!known());
    billd::passes::hand_over_references(&c.billd_state)
        .await
        .unwrap();
    assert!(known());
}

/// A transfer under the balance's reference tops it up without anyone typing it in.
#[tokio::test]
async fn a_transfer_tops_the_balance_up_and_a_return_takes_it_off_once() {
    let Some(c) = common::ctx(date!(2026 - 11 - 01)).await else {
        return;
    };
    let accounts = c.accounts.clone();
    let (account, sub) = c.mobile_subscription().await;
    c.set_today(date!(2026 - 11 - 04)).await;
    ok(
        &c,
        "POST",
        "/prepaid/enrollments",
        json!({"account": account, "subscriptions": [sub], "cap_cents": 500}),
    )
    .await;
    wallet::deliver(&c).await;
    let rf = wallet::wallet(&c, &account).await["rf"]
        .as_str()
        .unwrap()
        .to_owned();
    at_once(&c, &rf).await;
    // The feed forgot everything before the first reference: nothing of ours was in it.
    accounts.outcome(&paid(&account, "old", "booked", &json!({})));
    accounts.forget(1);
    c.set_today(date!(2026 - 11 - 05)).await;
    assert_eq!(
        accounts.payment_references.lock().unwrap()[&rf],
        json!({"account": account, "contract": format!("telco:prepaid/{account}")})
    );
    let balance = async || wallet::wallet(&c, &account).await["balance_cents"].clone();
    assert_eq!(balance().await, 0);

    // Several at once, and around them what is no top-up of this balance: a payment for another
    // contract, one under a reference it never registered, one in francs, a payout, the
    // account's own release, and a document that is no outcome at all.
    accounts.transfer(&rf, "bank:2026-11-05/1", "20.00", "2026-11-05");
    for stranger in strangers(&account) {
        accounts.outcome(&stranger);
    }
    accounts.state(&json!({"account": account, "payment": "broken", "state": "booked"}));
    accounts.transfer(&rf, "bank:2026-11-05/2", "5.50", "2026-11-01");
    c.set_today(date!(2026 - 11 - 05)).await;
    assert_eq!(balance().await, 2550);
    let w = wallet::wallet(&c, &account).await;
    assert_eq!(
        (&w["movements"][0]["date"], &w["movements"][1]["date"]),
        (&json!("2026-11-04"), &json!("2026-11-05")),
        "the bank's day, but not before the balance began"
    );

    // Read again, delivered again: still once.
    sqlx::query("UPDATE payment_feed SET next = 1")
        .execute(&c.pool)
        .await
        .unwrap();
    c.set_today(date!(2026 - 11 - 05)).await;
    assert_eq!(balance().await, 2550);

    // A clerk was faster: the payment counts once, and what waits behind it goes on.
    let by_hand = reqwest::Client::new()
        .post(format!("{}/prepaid/top-ups", c.charging_url))
        .bearer_auth(common::TOKEN)
        .json(&json!({"account": account, "payment": "bank:3", "amount_cents": 1000, "date": "2026-11-05"}))
        .send()
        .await
        .unwrap();
    assert_eq!(by_hand.status(), StatusCode::OK);
    accounts.transfer(&rf, "bank:3", "10.00", "2026-11-04");
    accounts.set(Mood::Down);
    c.set_today(date!(2026 - 11 - 06)).await;
    assert_eq!(balance().await, 3550);
    accounts.set(Mood::Accepts);
    accounts.transfer(&rf, "bank:4", "1.00", "2026-11-06");
    c.set_today(date!(2026 - 11 - 06)).await;
    assert_eq!(balance().await, 3650);

    // The bank takes one back: the balance goes down by itself, on the bank's day, once.
    accounts.take_back("bank:2026-11-05/1", "FRAD", "2026-11-06");
    // One the balance never had leaves it alone, and so does a payout taken back.
    let own = json!({"contract": format!("telco:prepaid/{account}"), "reason": "DUPL"});
    accounts.outcome(&paid(&account, "lost", "returned", &own));
    let payout = json!({"contract": format!("telco:prepaid/{account}"), "reason": "DUPL", "direction": "out"});
    accounts.outcome(&paid(&account, "payout", "returned", &payout));
    c.set_today(date!(2026 - 11 - 07)).await;
    assert_eq!(balance().await, 1650);
    let w = wallet::wallet(&c, &account).await;
    let back = w["movements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "reversal")
        .expect("the return is in the balance's history");
    assert_eq!(back["date"], "2026-11-06");
    assert_eq!(
        back["delta_cents"], -2000,
        "exactly what the payment brought"
    );
    assert_eq!(
        back["reason"],
        "Von der Bank zurückgebucht: Verdacht auf Betrug (FRAD)"
    );
    sqlx::query("UPDATE payment_feed SET next = 0")
        .execute(&c.pool)
        .await
        .unwrap();
    c.set_today(date!(2026 - 11 - 07)).await;
    assert_eq!(balance().await, 1650);
    c.finish().await;
}

/// A `payment-outcome@1` of 20 € for `account` in `state`, changed by `change`.
fn paid(account: &str, payment: &str, state: &str, change: &Value) -> Value {
    let mut o = json!({"profile": "payment-outcome@1", "client_reference": format!("{payment}-{state}"),
        "account": account, "payment": payment, "state": state, "direction": "in", "on": "2026-11-05",
        "amount": {"currency": "EUR", "value": "20.00", "scale": 2}});
    for (k, v) in change.as_object().unwrap() {
        o[k] = v.clone();
    }
    o
}

/// Outcomes for the account that are no top-up of its balance: a payment for another
/// contract, one under a reference it never registered, one in francs, a payout, and the
/// account's own release.
fn strangers(account: &str) -> Vec<Value> {
    let own = json!({"contract": format!("telco:prepaid/{account}")});
    [
        (
            "deposit",
            "booked",
            json!({"contract": format!("telco:contract/{account}")}),
        ),
        (
            "foreign-rf",
            "booked",
            json!({"rf_reference": "RF0399999999"}),
        ),
        (
            "francs",
            "booked",
            json!({"amount": {"currency": "CHF", "value": "20.00", "scale": 2}}),
        ),
        (
            "payout",
            "paid_out",
            json!({"direction": "out", "settled": [{"charge": "gutschrift/1",
            "amount": {"currency": "EUR", "value": "20.00", "scale": 2}}]}),
        ),
        ("released", "released", json!({})),
    ]
    .into_iter()
    .map(|(id, state, mut change)| {
        for (k, v) in own.as_object().unwrap() {
            change
                .as_object_mut()
                .unwrap()
                .entry(k)
                .or_insert(v.clone());
        }
        paid(account, id, state, &change)
    })
    .collect()
}
