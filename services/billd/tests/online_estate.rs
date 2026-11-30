//! An actual network client, four service owners, a booked top-up and a mediation copy.
#[path = "common/charging.rs"]
mod charging;
mod common;
use charging::start;
use common::{
    Ctx, TOKEN,
    wallet::{fund, wallet},
};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use time::macros::date;

async fn ready(c: &Ctx, api: bool) -> (String, String) {
    let (account, sub) = c.mobile_subscription().await;
    if api {
        let (code,reply)=c.call("POST",&format!("/subscriptions/{sub}/plan-change"),Some(json!({"from":"2026-11-01","plan":"prepaid-api","book_version":"example-api@2026-11"}))).await;
        assert!(code.is_success(), "{reply}");
    }
    c.set_today(date!(2026 - 11 - 04)).await;
    let (code, reply) = c
        .call(
            "POST",
            "/prepaid/enrollments",
            Some(json!({"account":account,"subscriptions":[sub],"cap_cents":300})),
        )
        .await;
    assert!(code.is_success(), "{reply}");
    billd::prepaid::deliver(&c.pool, c.billd_state.ledger.as_ref().unwrap())
        .await
        .unwrap();
    fund(c, &account).await;
    (account, sub)
}

const SUPI: &str = "imsi-262010000000001";
fn invocation(id: u32, seq: u32, group: &Value) -> Value {
    json!({"subscriberIdentifier":SUPI,"chargingId":id,"nfConsumerIdentification":{"nodeFunctionality":"NEF"},"invocationTimeStamp":"2026-11-04T11:00:00Z","invocationSequenceNumber":seq,"multipleUnitUsage":[group]})
}
async fn send(http: &Client, url: &str, input: &Value) -> Response {
    http.post(url)
        .bearer_auth("test-charging-client-token")
        .json(input)
        .send()
        .await
        .unwrap()
}
async fn open(http: &Client, url: &str, id: u32, want: u32, expect: u32) -> String {
    let cmd = invocation(
        id,
        0,
        &json!({"ratingGroup":7,"requestedUnit":{"serviceSpecificUnits":want}}),
    );
    let reply = send(http, url, &cmd).await;
    let status = reply.status();
    let loc = reply
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned());
    let body: Value = reply.json().await.unwrap();
    assert_eq!(status, 201, "{body}");
    assert_eq!(
        body["multipleUnitInformation"][0]["grantedUnit"]["serviceSpecificUnits"],
        expect
    );
    let duplicate = send(http, url, &cmd).await;
    assert_eq!(duplicate.json::<Value>().await.unwrap(), body);
    loc.unwrap()
}
async fn release(http: &Client, resource: &str, id: u32, used: u32) {
    let cmd = invocation(
        id,
        1,
        &json!({"ratingGroup":7,"usedUnitContainer":[{"localSequenceNumber":1,"serviceSpecificUnits":used}]}),
    );
    for _ in 0..2 {
        let res = send(http, &format!("{resource}/release"), &cmd).await;
        let code = res.status();
        assert_eq!(code, 204, "{}", res.text().await.unwrap());
    }
}

#[tokio::test]
async fn network_api_usage_reconciles_with_one_funded_journal_effect() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (account, sub) = ready(&c, true).await;
    let (url, state, server) = start(&c).await;
    let http = Client::new();
    http.put(format!("{url}/charging-bindings/{sub}")).bearer_auth(TOKEN).json(&json!({"account":account,"consumer":"network","subscriber":SUPI,"rating_group":7,"kind":"api-call","unit":"count"})).send().await.unwrap().error_for_status().unwrap();
    let base = format!("{url}{}", chargingd::BASE);
    let first = open(&http, &base, 11, 120, 120).await;
    let second = open(&http, &base, 12, 20, 10).await;
    assert_eq!(wallet(&c, &account).await["reserved_cents"], 300);
    release(&http, &format!("{url}{second}"), 12, 10).await;
    assert_eq!(wallet(&c, &account).await["reserved_cents"], 300);
    release(&http, &format!("{url}{first}"), 11, 112).await;
    chargingd::sweep(&state).await.unwrap();
    let settled = wallet(&c, &account).await;
    assert_eq!(settled["reserved_cents"], 0);
    assert_eq!(settled["available_cents"], 1780);
    assert_eq!(settled["spent_cents"], 220);
    for (location, n) in [(&first, 112), (&second, 10)] {
        let id = location.rsplit('/').next().unwrap();
        let session: Value = http
            .get(format!("{url}/charging-sessions/{id}"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let evidence = session["history"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["operation"] == "release")
            .unwrap();
        let copy = json!({"records":[{"subscription":sub,"id":format!("mediation-{id}"),"kind":"api-call","quantity":n,"date":"2026-11-04","online_report":evidence["report_id"]}]});
        let (code, receipt) = c.call("POST", "/usage", Some(copy)).await;
        assert!(code.is_success(), "{receipt}");
        assert_eq!(receipt["reconciliation"], 1, "{receipt}");
    }
    let (_, matched) = c
        .call("GET", "/online-charging/reconciliation?month=2026-11", None)
        .await;
    assert_eq!(matched["matched"], 2, "{matched}");
    assert_eq!(wallet(&c, &account).await["spent_cents"], 220);
    server.abort();
    drop(state);
    c.finish().await;
}

#[tokio::test]
async fn data_grant_replays_the_offline_tariff_across_its_included_volume() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (account, sub) = ready(&c, false).await;
    let (url, state, server) = start(&c).await;
    let http = Client::new();
    http.put(format!("{url}/charging-bindings/{sub}")).bearer_auth(TOKEN)
        .json(&json!({"account":account,"consumer":"network","subscriber":SUPI,"rating_group":1,"kind":"data","unit":"bytes"}))
        .send().await.unwrap().error_for_status().unwrap();
    let initial = invocation(
        77,
        0,
        &json!({"ratingGroup":1,"requestedUnit":{"totalVolume":26_500_000_000_u64}}),
    );
    let res = send(&http, &format!("{url}{}", chargingd::BASE), &initial).await;
    assert_eq!(res.status(), 201);
    let resource = format!("{url}{}", res.headers()["location"].to_str().unwrap());
    assert_eq!(wallet(&c, &account).await["reserved_cents"], 300);
    let mid = invocation(
        77,
        1,
        &json!({"ratingGroup":1,"usedUnitContainer":[{"localSequenceNumber":1,"totalVolume":20_000_000_000_u64}],"requestedUnit":{"totalVolume":6_500_000_000_u64}}),
    );
    let res = send(&http, &format!("{resource}/update"), &mid).await;
    let status = res.status();
    let body = res.json::<Value>().await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["multipleUnitInformation"][0]["grantedUnit"]["totalVolume"],
        6_500_000_000_u64
    );
    let close = invocation(
        77,
        2,
        &json!({"ratingGroup":1,"usedUnitContainer":[{"localSequenceNumber":2,"totalVolume":6_500_000_000_u64}]}),
    );
    assert_eq!(
        send(&http, &format!("{resource}/release"), &close)
            .await
            .status(),
        204
    );
    let w = wallet(&c, &account).await;
    assert_eq!(w["reserved_cents"], 0);
    assert_eq!(w["available_cents"], 1700);
    assert_eq!(w["spent_cents"], 300); // Same EUR 3.00 usage line as the offline overage golden case.
    server.abort();
    drop(state);
    c.finish().await;
}

/// Measures a closed-loop client against four service HTTP routers and PostgreSQL.
#[tokio::test]
#[ignore = "run explicitly against PostgreSQL for a local end-to-end latency sample"]
async fn four_service_quota_latency() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (account, sub) = ready(&c, true).await;
    let (url, state, server) = start(&c).await;
    let http = Client::new();
    http.put(format!("{url}/charging-bindings/{sub}"))
        .bearer_auth(TOKEN)
        .json(&json!({
            "account":account, "consumer":"network", "subscriber":SUPI,
            "rating_group":7, "kind":"api-call", "unit":"count"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    let mut measured = [Vec::new(), Vec::new()];
    let started = std::time::Instant::now();
    for lane in 0..4 {
        let root = url.clone();
        let client = http.clone();
        jobs.spawn(async move {
            let mut observations = Vec::new();
            for round in 0..8 {
                let id = 1 + lane * 8 + round;
                let mut resource = format!("{root}{}", chargingd::BASE);
                for seq in 0..=2 {
                    let group = match seq {
                        0 => json!({"ratingGroup":7,"requestedUnit":{"serviceSpecificUnits":1}}),
                        1 => json!({"ratingGroup":7,"usedUnitContainer":[{"localSequenceNumber":1,"serviceSpecificUnits":1}],"requestedUnit":{"serviceSpecificUnits":1}}),
                        _ => json!({"ratingGroup":7,"usedUnitContainer":[{"localSequenceNumber":2,"serviceSpecificUnits":1}]})
                    };
                    let endpoint = match seq {
                        0 => resource.clone(),
                        1 => format!("{resource}/update"),
                        _ => format!("{resource}/release"),
                    };
                    let payload = invocation(id,seq,&group);
                    let start = std::time::Instant::now();
                    let response = send(&client,&endpoint,&payload).await;
                    assert_eq!(response.status().as_u16(),[201,200,204][seq as usize]);
                    if seq == 0 {
                        resource = format!("{root}{}",response.headers()["location"].to_str().unwrap());
                    }
                    response.bytes().await.unwrap();
                    if seq < 2 {
                        observations.push((seq as usize,start.elapsed().as_micros()));
                    }
                }
            }
            observations
        });
    }
    while let Some(result) = jobs.join_next().await {
        for (operation, elapsed) in result.unwrap() {
            measured[operation].push(elapsed);
        }
    }
    println!(
        "32 complete sessions, four clients on one wallet, elapsed {:.3}s",
        started.elapsed().as_secs_f64()
    );
    for (name, mut times) in ["Create", "Update"].into_iter().zip(measured) {
        times.sort_unstable();
        println!(
            "{name} p50/p95/p99 in microseconds: {}/{}/{}",
            times[15], times[30], times[31]
        );
    }
    assert_eq!(wallet(&c, &account).await["reserved_cents"], 0);
    server.abort();
    drop(state);
    c.finish().await;
}
