//! Source replay and cohort controls survive out-of-order batches.
mod common;

use serde_json::{Value, json};
use time::macros::date;
use uuid::Uuid;

async fn batch(c: &common::Ctx, id: Uuid, source: &str, body: &Value) -> (u16, Value) {
    let (status, reply) = c
        .raw(
            "PUT",
            &format!("/mobile-batches/{id}"),
            Some(body.to_string()),
            Some(source),
        )
        .await;
    (status.as_u16(), reply)
}

#[tokio::test]
async fn source_receipts_are_immutable_and_held_quantities_conserve() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let mut input: Value =
        serde_json::from_str(include_str!("../../../samples/mobile/batch.json")).unwrap();
    let record = &input["records"][0];
    let quantity = record["quantity"].as_i64().unwrap();
    let east = "east-switch-test-token";
    let west = "west-switch-test-token";
    let id = Uuid::now_v7();
    let (a, b) = tokio::join!(batch(&c, id, east, &input), batch(&c, id, east, &input));
    assert_eq!(a.0, 200, "{}", a.1);
    assert_eq!(a, b);
    assert_eq!(a.1["quantities"]["held"]["bytes"], quantity);
    let (status, replay) = batch(&c, Uuid::now_v7(), east, &input).await;
    assert_eq!(status, 200);
    assert_eq!(replay["quantities"]["duplicate"]["bytes"], quantity);
    let (status, cohort) = c
        .call("GET", "/mobile-holds?source=switch-east", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(cohort["received_records"], 1);
    assert_eq!(cohort["held_records"], 1);
    assert_eq!(cohort["held_quantities"]["bytes"], quantity.to_string());
    // A content-changing retry conflicts even under a fresh batch UUID.
    input["records"][0]["service_date"] = json!("2026-11-03");
    assert_eq!(batch(&c, id, east, &input).await.0, 409);
    assert_eq!(batch(&c, Uuid::now_v7(), east, &input).await.0, 409);
    let (status, other) = batch(&c, id, west, &input).await;
    assert_eq!(status, 200, "{other}");
    assert_eq!(other["quantities"]["held"]["bytes"], quantity);
    assert_ne!(other["rows"][0]["id"], a.1["rows"][0]["id"]);
    input["records"][0]["quantity"] = json!(quantity + 1);
    assert_eq!(batch(&c, Uuid::now_v7(), east, &input).await.0, 422);
    input["records"][0]["quantity"] = json!(quantity);
    input["records"][0]["network"]["serving_country"] = json!("private-subscriber-identifier");
    assert_eq!(batch(&c, Uuid::now_v7(), east, &input).await.0, 422);
    c.set_today(date!(2026 - 11 - 06)).await;
    let (_, today) = c.call("GET", "/mobile-holds", None).await;
    assert_eq!(today["received_records"], 0);
    let (_, open) = c.call("GET", "/mobile-holds?scope=open", None).await;
    assert_eq!(open["held_records"], 2);
    assert_eq!(open["oldest_held_on"], "2026-11-05");
    assert_eq!(open["held_quantities"]["bytes"], (2 * quantity).to_string());
    c.finish().await;
}
