//! A confirmation matures once, only for its owner, and a reopening revises the original cohort.
mod common;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::json;
use telco_service::auth::{Key, Keys, Role};
use time::macros::date;
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test]
async fn contact_cohort_requires_a_customer_and_survives_replay_and_reopening() {
    let Some(c) = common::ctx(date!(2026 - 11 - 20)).await else {
        return;
    };
    let (_, a, _) = c.signup().await;
    let account: Uuid = a.parse().unwrap();
    let ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    for id in ids {
        for _ in 0..2 {
            let (status, body) = c
                .call(
                    "PUT",
                    &format!("/agent/contacts/{id}"),
                    Some(json!({"account":a})),
                )
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        }
    }
    let answer = retained_answer(&c, account, ids[0]).await;
    let confirm = json!({"outcome":"confirmed","account":a,"answer":answer});
    let path = format!("/agent/contacts/{}/outcome", ids[0]);
    assert_eq!(
        c.call("PUT", &path, Some(confirm.clone())).await.0,
        StatusCode::FORBIDDEN
    );
    let app = billd::router(
        c.billd_state.clone(),
        Keys(std::sync::Arc::new(vec![Key {
            name: "customer".into(),
            role: Role::Customer(account),
            secret: "consumer-test-key".into(),
            scope: telco_service::filter::Scope::ALL,
        }])),
        None,
    );
    for (id, want) in [
        (ids[1], StatusCode::UNPROCESSABLE_ENTITY),
        (ids[0], StatusCode::NO_CONTENT),
        (ids[0], StatusCode::NO_CONTENT),
    ] {
        let req = Request::put(format!("/agent/contacts/{id}/outcome"))
            .header("authorization", "Bearer consumer-test-key")
            .header("content-type", "application/json")
            .body(Body::from(confirm.to_string()))
            .unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), want);
    }
    assert_eq!(
        c.call(
            "PUT",
            &format!("/agent/contacts/{}/outcome", ids[1]),
            Some(json!({"outcome":"handoff","account":a}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let query = "/agent/contact-metrics?month=2026-11";
    let (_, early) = c.call("GET", query, None).await;
    assert_eq!(early["awaiting_follow_up"], 1);
    c.set_today(date!(2026 - 11 - 27)).await;
    let (_, m) = c.call("GET", query, None).await;
    assert_eq!(
        (
            m["eligible"].as_i64(),
            m["confirmed_self_service"].as_i64(),
            m["handoffs"].as_i64()
        ),
        (Some(3), Some(1), Some(1))
    );
    assert_eq!(m["self_service_percent"], 33);
    assert_eq!(
        c.call(
            "PUT",
            &path,
            Some(json!({"outcome":"reopened","account":a}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, m) = c.call("GET", query, None).await;
    assert_eq!(m["confirmed_self_service"], 0);
    assert_eq!(m["reopened"], 1);
    assert_eq!(m["unresolved"], 3);
    c.finish().await;
}

async fn retained_answer(c: &common::Ctx, account: Uuid, contact: Uuid) -> Uuid {
    let answer = Uuid::new_v4();
    let evidence = Uuid::new_v4();
    sqlx::query("INSERT INTO agent_evidence(id,account,body) VALUES ($1,$2,'{}')")
        .bind(evidence)
        .bind(account)
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO agent_answers(id,account,contact_id,evidence,body) VALUES ($1,$2,$3,$4,'{}')",
    )
    .bind(answer)
    .bind(account)
    .bind(contact)
    .bind(evidence)
    .execute(&c.pool)
    .await
    .unwrap();
    answer
}
