//! A booked top-up funds cumulative usage; the invoice still collects only the plan fee.
mod common;
use common::wallet::{fund, wallet};

use axum::http::StatusCode;
use serde_json::{Value, json};
use time::macros::date;

async fn deliver(c: &common::Ctx) {
    billd::prepaid::deliver(&c.pool, c.billd_state.ledger.as_ref().unwrap())
        .await
        .unwrap();
    let errors: Vec<String> =
        sqlx::query_scalar("SELECT error FROM prepaid_delivery WHERE error IS NOT NULL")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert!(errors.is_empty(), "{errors:?}");
}
async fn data(c: &common::Ctx, subscription: &str, id: &str, date: &str, quantity: u64) -> Value {
    let (status,receipt)=c.call("POST","/usage",Some(json!({"records":[{"subscription":subscription,"id":id,"kind":"data","quantity":quantity,"date":date}]}))).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    receipt
}
async fn check_statement(c: &common::Ctx, account: &str) {
    let url = format!("{}/prepaid/wallets/{account}/html", c.accounting_url);
    let client = reqwest::Client::new();
    assert_eq!(
        client.get(&url).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let response = client
        .get(url)
        .bearer_auth(common::TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let html = response.text().await.unwrap();
    for visible in [
        "15,00 €",
        "0,60 €",
        "Vom Betreiber übernommen",
        "Leistungsmonat 2026-11",
    ] {
        assert!(html.contains(visible), "{visible}");
    }
    assert!(!html.contains("usage_sha256"));
}

async fn verify_repricing(c: &common::Ctx, account: &str, sub: &str) {
    let path = format!("/subscriptions/{sub}/plan-change");
    for (plan, rated, available) in [("daten-flex", 2790, 1500), ("smart-25", 180, 1820)] {
        let (s,v)=c.call("POST",&path,Some(json!({"from":"2026-11-04","plan":plan,"book_version":"example-mobile@2026-11"}))).await;
        assert_eq!(s, 200, "{v}");
        deliver(c).await;
        let w = wallet(c, account).await;
        assert_eq!(w["movements"][0]["input"]["rated_cents"], rated);
        assert_eq!(w["available_cents"], available);
    }
}

#[tokio::test]
async fn prepaid_usage_survives_late_delivery_and_never_enters_the_receivable() {
    let Some(c) = common::ctx(date!(2026 - 11 - 01)).await else {
        return;
    };
    let (account, sub) = c.mobile_subscription().await;
    c.set_today(date!(2026 - 11 - 04)).await;
    let enroll = json!({"account":account,"subscriptions":[sub],"cap_cents":500});
    for _ in 0..2 {
        let (status, body) = c
            .call("POST", "/prepaid/enrollments", Some(enroll.clone()))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    }
    deliver(&c).await;
    fund(&c, &account).await;
    for (id, day, quantity, balance) in [
        ("included", "2026-11-04", 25_000_000_000_u64, 2000),
        ("over", "2026-11-03", 1_600_000_000, 1680),
        ("cap", "2026-11-04", 900_000_000, 1500),
    ] {
        assert_eq!(data(&c, &sub, id, day, quantity).await["accepted"], 1);
        assert_eq!(data(&c, &sub, id, day, quantity).await["duplicates"], 1);
        if id == "cap" {
            c.set_today(date!(2026 - 12 - 01)).await;
            let hold = c
                .call("GET", &format!("/billing-accounts/{account}/holds"), None)
                .await
                .1;
            assert!(
                hold.as_array()
                    .unwrap()
                    .iter()
                    .any(|h| h["code"] == "prepaid.pending"),
                "{hold}"
            );
        }
        deliver(&c).await;
        assert_eq!(wallet(&c, &account).await["available_cents"], balance);
    }
    c.set_today(date!(2026 - 12 - 01)).await;
    let bills_url = format!("/billing-accounts/{account}/bills");
    let (s, sealed) = c.call("GET", &bills_url, None).await;
    assert_eq!(s, 200);
    let bills = sealed.as_array().unwrap();
    assert_eq!(bills.len(), 2, "{sealed}");
    assert_eq!(bills[1]["gross"], "9.99");
    assert_eq!(
        c.settlement(bills[1]["id"].as_str().unwrap()).await["open"],
        "9.99"
    );
    data(&c, &sub, "late", "2026-11-02", 300_000_000).await;
    c.assert_pending_finance("2026-11", 0).await;
    c.assert_pending_finance("2026-12", 1).await;
    deliver(&c).await;
    c.assert_pending_finance("2026-12", 0).await;
    let w = wallet(&c, &account).await;
    assert_eq!(w["available_cents"], 1500);
    check_statement(&c, &account).await;
    let late = &w["movements"][0];
    assert_eq!(
        late["result"],
        json!({"funded_cents":500,"absorbed_cents":60})
    );
    let evidence = late["input"]["evidence"].as_str().unwrap();
    let (s, rating) = c
        .call("GET", &format!("/prepaid/ratings/{evidence}"), None)
        .await;
    assert_eq!(s, 200, "{rating}");
    let history = c
        .call(
            "GET",
            &format!("/subscriptions/{sub}/usage?period=2026-11"),
            None,
        )
        .await
        .1;
    let record = history["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "late")
        .unwrap();
    assert_eq!(record["prepaid_revision"], 4);
    assert!(record["bill_id"].is_null());
    assert_eq!(rating["revision"], 4);
    assert_eq!(rating["rated_cents"], 560);
    assert_eq!(rating["receipt"], late["result"]);
    assert_eq!(rating["evidence"]["usage"].as_array().unwrap().len(), 4);
    assert_eq!(c.call("GET", &bills_url, None).await.1, sealed);
    let (s, metrics) = c.call("GET", "/prepaid/rating-metrics", None).await;
    assert_eq!(s, 200, "{metrics}");
    assert_eq!(metrics["pending"], 0);
    assert_eq!(metrics["posted_updates"], 4);
    assert!(metrics["posting_p95_seconds"].is_number());
    verify_repricing(&c, &account, &sub).await;
    assert_eq!(c.call("GET", &bills_url, None).await.1, sealed);
    c.finish().await;
}

/// Local acceptance workload through the HTTP intake, ordinary rater, durable booking
/// worker, wallet journal and OSS proposal. Run explicitly against a fresh test database.
#[tokio::test]
#[ignore = "30-second sustained load measurement"]
async fn prepaid_decision_latency() {
    use std::time::Duration;
    use tokio::time::MissedTickBehavior;
    let Some(c) = common::ctx(date!(2026 - 11 - 01)).await else {
        return;
    };
    let rate: u32 = std::env::var("TELCO_PREPAID_LOAD_PER_SECOND")
        .map_or(1, |s| s.parse().expect("integer rate"));
    assert!((1..=100).contains(&rate));
    let updates = rate * 30;
    let (account, sub) = c.mobile_subscription().await;
    c.set_today(date!(2026 - 11 - 04)).await;
    let (status, reply) = c
        .call(
            "POST",
            "/prepaid/enrollments",
            Some(json!({"account":account,"subscriptions":[sub],"cap_cents":500})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{reply}");
    deliver(&c).await;
    fund(&c, &account).await;

    let state = c.billd_state.clone();
    let worker = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            billd::prepaid::deliver(&state.pool, state.ledger.as_ref().unwrap())
                .await
                .unwrap();
        }
    });
    let (sent, elapsed) = send_at_rate(&c, &sub, rate, updates).await;
    let revisions=tokio::time::timeout(Duration::from_secs(120),async{
        loop {
            let posted:Vec<(String,time::OffsetDateTime)>=sqlx::query_as(
                "SELECT u->'record'->>'id',d.posted_at FROM prepaid_delivery d
                 JOIN prepaid_ratings r ON d.rating=r.id CROSS JOIN LATERAL jsonb_array_elements(r.new_usage) u
                 WHERE d.posted_at IS NOT NULL")
                .fetch_all(&c.pool).await.unwrap();
            if posted.len()==sent.len(){break posted;}
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.expect("worker did not drain");
    worker.abort();
    let mut timings: Vec<_> = revisions
        .into_iter()
        .map(|(id, end)| (end - sent[&id]).whole_milliseconds())
        .collect();
    timings.sort_unstable();
    let p95 = timings[(timings.len() * 95).div_ceil(100) - 1];
    assert!(timings[0] >= 0, "database clock moved backwards");

    let snapshot = wallet(&c, &account).await;
    assert_eq!(snapshot["restriction"]["reason"], "cap");
    assert_eq!(snapshot["restriction"]["status"], "pending");
    let (_, metrics) = c.call("GET", "/prepaid/rating-metrics", None).await;
    assert_eq!(metrics["posted_updates"], updates);
    eprintln!(
        "prepaid load: {updates} updates / {elapsed:?}, HTTP send to committed accounting acknowledgement p95 {p95} ms, rating-queue metrics {metrics}"
    );
    c.finish().await;
    assert!(
        elapsed < std::time::Duration::from_secs(32),
        "offered rate fell behind: {elapsed:?}"
    );
    assert!(p95 <= 5000, "end-to-end p95 {p95} ms");
}

async fn send_at_rate(
    c: &common::Ctx,
    sub: &str,
    rate: u32,
    updates: u32,
) -> (
    std::collections::HashMap<String, time::OffsetDateTime>,
    std::time::Duration,
) {
    use std::time::Duration;
    let client = reqwest::Client::new();
    let intake = format!("{}/usage", c.billd_url);
    let mut schedule = tokio::time::interval(Duration::from_secs(1) / rate);
    let started = schedule.tick().await;
    let mut requests = tokio::task::JoinSet::new();
    let mut sent = std::collections::HashMap::new();
    for i in 0..updates {
        if i > 0 {
            schedule.tick().await;
        }
        let id = format!("load-{i}");
        let quantity = if i == 0 {
            25_000_000_000_u64
        } else {
            100_000_000
        };
        let request=client.post(&intake).bearer_auth(common::TOKEN)
            .json(&json!({"records":[{"subscription":sub,"id":id,"kind":"data","quantity":quantity,"date":"2026-11-04"}]}));
        let before_http: time::OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        sent.insert(id, before_http);
        requests.spawn(async move {
            let result: Value = request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(result["accepted"], 1, "{result}");
        });
    }
    let elapsed = started.elapsed();
    while let Some(result) = requests.join_next().await {
        result.unwrap();
    }
    (sent, elapsed)
}

#[tokio::test]
async fn checked_wallet_answer_uses_actual_topup_balance_and_current_month_spending() {
    use std::sync::Arc;
    use telco_service::auth::{Key, Keys, Role};
    use uuid::Uuid;

    let Some(mut c) = common::ctx(date!(2026 - 11 - 01)).await else {
        return;
    };
    let (account, sub) = c.mobile_subscription().await;
    c.set_today(date!(2026 - 11 - 04)).await;
    let (status, body) = c
        .call(
            "POST",
            "/prepaid/enrollments",
            Some(json!({"account":account,"subscriptions":[sub],"cap_cents":500})),
        )
        .await;
    assert_eq!(status, 202, "{body}");
    deliver(&c).await;
    fund(&c, &account).await;
    data(&c, &sub, "spent", "2026-11-04", 28_500_000_000).await;
    deliver(&c).await;

    let a = account.parse::<Uuid>().unwrap();
    let keys = Keys(Arc::new(vec![
        Key {
            name: "customer".into(),
            role: Role::Customer(a),
            secret: common::TOKEN.into(),
            scope: telco_service::filter::Scope::ALL,
        },
        Key {
            name: "foreign".into(),
            role: Role::Proposer(Uuid::now_v7()),
            secret: "test-foreign-owner".into(),
            scope: telco_service::filter::Scope::ALL,
        },
    ]));
    let portal = billd::router(c.billd_state.clone(), keys, None);
    let operator = std::mem::replace(&mut c.app, portal);
    let path = format!("/billing-accounts/{a}");
    let capture = format!("{path}/agent-evidence");
    let check = format!("{path}/agent-answers");
    let denied = c
        .raw(
            "POST",
            &capture,
            Some(json!({"kind":"wallet"}).to_string()),
            Some("test-foreign-owner"),
        )
        .await;
    assert_eq!(denied.0, 404);
    let (s, e) = c
        .call("POST", &capture, Some(json!({"kind":"wallet"})))
        .await;
    assert_eq!(s, 201, "{e}");
    let contact = Uuid::now_v7();
    let (s, msg) = c
        .call(
            "PUT",
            &format!("/agent/contacts/{contact}"),
            Some(json!({"account":account})),
        )
        .await;
    assert_eq!(s, 204, "{msg}");
    let claims = json!([
        {"field":"last_topup","value":"20,00","unit":"eur"},
        {"field":"spent","value":"5.00","unit":"eur"},
        {"field":"available","value":"15,00","unit":"eur"},
        {"field":"as_of","value":"04.11.2026","unit":"date"},
        {"field":"period","value":"11.2026","unit":"month"}]);
    let req = json!({"contact_id":contact,"evidence":e["id"],"claims":claims});
    reject_unverified_claims(&c, &check, &req).await;
    let (s, answer) = c.call("POST", &check, Some(req)).await;
    assert_eq!(s, 201, "{answer}, {e}");
    assert!(
        answer["text"]
            .as_str()
            .unwrap()
            .starts_with("KI-gestützte Antwort.")
    );
    assert_eq!(answer["sentences"][0]["fact"]["value"], "20.00");
    assert_eq!(answer["sentences"][1]["fact"]["value"], "5.00");
    assert_eq!(answer["sentences"][2]["fact"]["value"], "15.00");
    let retained = format!("{check}/{}", answer["id"].as_str().unwrap());
    assert_eq!(c.call("GET", &retained, None).await.1, answer);
    assert_eq!(
        c.raw("GET", &retained, None, Some("test-foreign-owner"))
            .await
            .0,
        404
    );
    c.app = operator;
    c.set_today(date!(2026 - 11 - 05)).await;
    let proposal = json!({"id":Uuid::now_v7(),"account":a,"contact_id":contact,
        "reason":"Kundenanfrage","action":{"kind":"dispute-answer","answer_id":answer["id"]}});
    let (s, problem) = c.call("POST", "/agent/proposals", Some(proposal)).await;
    assert_eq!(s, 409, "{problem}");
    assert_eq!(problem["code"], "agent.evidence-stale");
    assert_eq!(c.call("GET", &retained, None).await.1, answer);
    c.finish().await;
}

async fn reject_unverified_claims(c: &common::Ctx, check: &str, req: &Value) {
    for (field, value, unit) in [
        ("spent", "15,00", "eur"),
        ("spent", "-5.00", "eur"),
        ("spent", "5.00", "identifier"),
        ("as_of", "05.11.2026", "date"),
        ("total", "25.00", "eur"),
    ] {
        let mut bad = req.clone();
        bad["claims"][1] = json!({"field":field,"value":value,"unit":unit});
        let (status, msg) = c.call("POST", check, Some(bad)).await;
        assert_eq!(status, 422, "{msg}");
    }
    let retained: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_answers")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(retained, 0);
}
