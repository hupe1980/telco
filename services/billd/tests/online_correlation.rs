//! A CHF report supplies the meter once; mediation observations reconcile separately.
mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};
use time::macros::date;
use uuid::Uuid;

const CREDENTIAL: &str = "test-charging-service-token";

async fn chf(c: &common::Ctx, method: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    c.raw(method, path, Some(body.to_string()), Some(CREDENTIAL))
        .await
}

async fn prepaid(c: &common::Ctx) -> (String, String) {
    let (account, sub) = c.mobile_subscription().await;
    let (status, body) = c
        .call(
            "POST",
            "/prepaid/enrollments",
            Some(json!({"account":account,"subscriptions":[sub],"cap_cents":500})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    (account, sub)
}

async fn mobile_copy(c: &common::Ctx, sub: &str, id: Uuid, qty: u64) {
    let (status,body)=c.call("PUT",&format!("/mobile-mappings/{}",Uuid::now_v7()),Some(json!({"source":"switch-east","rating_group":101,"unit":"bytes","kind":"data","from":"2026-11-01"}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let batch = json!({"version":1,"records":[{"id":Uuid::now_v7(),"subscription":sub,"service_date":"2026-11-05","network":{"serving_country":"DE","access":"terrestrial"},"unit":"bytes","quantity":qty,"containers":[{"rating_group":101,"quantity":qty,"online_report":id}]}]});
    let path = format!("/mobile-batches/{}", Uuid::now_v7());
    let (status, body) = c
        .raw(
            "PUT",
            &path,
            Some(batch.to_string()),
            Some("east-switch-test-token"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"][0]["status"], "reconciliation");
    let second = c
        .raw(
            "PUT",
            &path,
            Some(batch.to_string()),
            Some("east-switch-test-token"),
        )
        .await;
    assert_eq!(second.1, body);
}

#[tokio::test]
async fn reordered_mobile_copy_reconciles_with_one_report_and_zero_offline_debits() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (account, sub) = prepaid(&c).await;
    let request = json!({"account":account,"subscription":sub,"day":"2026-11-05"});
    let ent = "/online-charging/entitlements";
    assert_eq!(
        c.call("POST", ent, Some(request.clone())).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        chf(
            &c,
            "POST",
            ent,
            &json!({"account":Uuid::now_v7(),"subscription":sub,"day":"2026-11-05"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let mut preflight = request.clone();
    preflight["claim"] = json!(false);
    assert_eq!(chf(&c, "POST", ent, &preflight).await.0, StatusCode::OK);
    let owned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM online_months)")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert!(!owned);
    let (status, pin) = chf(&c, "POST", ent, &request).await;
    assert_eq!(status, StatusCode::OK, "{pin}");
    assert_eq!(pin["book"], "example-mobile@2026-11");
    assert_eq!(pin["from"], "2026-11-05");
    assert_eq!(pin["through"], "2026-11-30");
    assert_eq!(chf(&c, "POST", ent, &request).await.1, pin);
    let id = Uuid::now_v7();
    let qty = 2_000_000_u64;
    mobile_copy(&c, &sub, id, qty).await;
    let queue = "/online-charging/reconciliation?month=2026-11";
    assert_eq!(c.call("GET", queue, None).await.1["pending_reports"], 1);
    let path = format!("/online-charging/reports/{id}");
    let payload = json!({"subscription":sub,"day":"2026-11-05","kind":"data","quantity":qty});
    for _ in 0..2 {
        let (status, v) = chf(&c, "PUT", &path, &payload).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    }
    let mut changed = payload;
    changed["quantity"] = json!(qty + 1);
    assert_eq!(
        chf(&c, "PUT", &path, &changed).await.0,
        StatusCode::CONFLICT
    );
    let history = c
        .call(
            "GET",
            &format!("/subscriptions/{sub}/usage?period=2026-11"),
            None,
        )
        .await
        .1;
    assert_eq!(history["records"][0]["online_report"], id.to_string());
    let counts = c.call("GET", queue, None).await.1;
    assert_eq!(counts["matched"], 1);
    assert_eq!(counts["channels"]["data"]["matched"], 1);
    let generic = json!({"records":[{"subscription":sub,"id":"secondary","date":"2026-11-05","kind":"data","quantity":qty+1,"online_report":id},
        {"subscription":sub,"id":"no-reference","date":"2026-11-05","kind":"data","quantity":12}]});
    assert_eq!(
        c.call("POST", "/usage", Some(generic.clone())).await.1["reconciliation"],
        2
    );
    assert_eq!(
        c.call("POST", "/usage", Some(generic)).await.1["duplicates"],
        2
    );
    let counts = c.call("GET", queue, None).await.1;
    assert_eq!(counts["conflicting"], 2);
    assert_eq!(counts["unmatched"], 1);
    assert_eq!(counts["pending_reports"], 0);
    let (status, service) = c.raw("GET", queue, None, Some(CREDENTIAL)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(service["conflicting"], 2);
    assert_eq!(service["entries"], json!([]));
    let (rows,units,offline):(i64,i64,i64)=sqlx::query_as("SELECT count(*),sum(quantity)::bigint,(SELECT count(*) FROM prepaid_ratings) FROM usage WHERE subscription_id=$1")
        .bind(sub.parse::<Uuid>().unwrap()).fetch_one(&c.pool).await.unwrap();
    assert_eq!((rows, units, offline), (1, i64::try_from(qty).unwrap(), 0));
    c.finish().await;
}

#[tokio::test]
async fn racing_offline_intake_and_first_online_entitlement_have_one_rating_owner() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (account, sub) = prepaid(&c).await;
    let enter = json!({"account":account,"subscription":sub,"day":"2026-11-05"});
    let offline = json!({"records":[{"subscription":sub,"id":"original","date":"2026-11-05","kind":"data","quantity":1300}]});
    let (grant, intake) = tokio::join!(
        chf(&c, "POST", "/online-charging/entitlements", &enter),
        c.call("POST", "/usage", Some(offline))
    );
    assert_eq!(intake.0, StatusCode::OK, "{}", intake.1);
    if grant.0 == StatusCode::OK {
        assert_eq!(intake.1["reconciliation"], 1);
        assert_eq!(intake.1["accepted"], 0);
    } else {
        assert_eq!(grant.0, StatusCode::CONFLICT, "{}", grant.1);
        assert_eq!(intake.1["accepted"], 1);
        assert_eq!(
            chf(&c, "POST", "/online-charging/entitlements", &enter)
                .await
                .0,
            StatusCode::CONFLICT
        );
    }
    c.finish().await;
}

#[tokio::test]
async fn a_stale_local_projection_cannot_authorize_a_restricted_subscription() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (account, sub) = prepaid(&c).await;
    let response = reqwest::Client::new()
        .post(format!(
            "{}/subscriptions/{sub}/restriction",
            c.contractd_url
        ))
        .bearer_auth(common::TOKEN)
        .json(&json!({"on":"2026-11-05"}))
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    let state: String = sqlx::query_scalar("SELECT state FROM subscriptions WHERE id=$1")
        .bind(sub.parse::<Uuid>().unwrap())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(state, "active");
    let req = json!({"account":account,"subscription":sub,"day":"2026-11-05"});
    let (status, b) = chf(&c, "POST", "/online-charging/entitlements", &req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{b}");
    assert_eq!(b["code"], "online.entitlement");
    c.finish().await;
}

#[tokio::test]
async fn fixed_voice_uses_one_unmatched_counter_and_holds_offline_wallet_calls() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (account, sub) = prepaid(&c).await;
    let key = format!("voice:{}", "a".repeat(64));
    let row = json!({"source":"east","rows":[{"row":1,"id":key,"subscription":sub,"date":"2026-11-05","kind":"calls-mobile","quantity":61}]});
    let post = |v: &Value| {
        let uri = format!(
            "{}/classified-voice-batches/{}",
            c.billd_url,
            Uuid::now_v7()
        );
        reqwest::Client::new()
            .put(uri)
            .bearer_auth("test-mediation-service-token")
            .json(v)
            .send()
    };
    let held: Value = post(&row)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(held["rows"][0]["status"], "held");
    assert_eq!(
        held["rows"][0]["reason"],
        "Über die Prepaid-Nutzungsschnittstelle einliefern"
    );
    let claim = json!({"account":account,"subscription":sub,"day":"2026-11-05"});
    assert_eq!(
        chf(&c, "POST", "/online-charging/entitlements", &claim)
            .await
            .0,
        StatusCode::OK
    );
    for outcome in ["reconciliation", "duplicate"] {
        let response: Value = post(&row)
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(response["rows"][0]["status"], outcome);
    }
    let mut changed = row;
    changed["rows"][0]["quantity"] = json!(62);
    let refused: Value = post(&changed)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(refused["rows"][0]["status"], "rejected");
    let totals = c
        .call("GET", "/online-charging/reconciliation?month=2026-11", None)
        .await
        .1;
    assert_eq!(totals["unmatched"], 1);
    assert_eq!(totals["channels"]["other"]["unmatched"], 1);
    assert_eq!(totals["entries"], json!([]));
    let units:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM usage)+(SELECT count(*) FROM online_copies)+(SELECT count(*) FROM prepaid_ratings)")
        .fetch_one(&c.pool).await.unwrap();
    assert_eq!(units, 0);
    c.finish().await;
}
