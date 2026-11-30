//! A real roaming data session can enter billing only through a commissioned feed.
mod common;

use serde_json::{Value, json};
use time::macros::date;
use uuid::Uuid;

async fn import(c: &common::Ctx, sub: &str, record: Uuid, proof: &Value) -> Value {
    let body = json!({"version":1,"records":[{"id":record,"subscription":sub,
        "service_date":"2026-11-05","unit":"bytes","quantity":5,
        "containers":[{"rating_group":101,"quantity":5}],
        "network":{"serving_country":"FR","access":"terrestrial","spend_control":proof}}]});
    let (s, v) = c
        .raw(
            "PUT",
            &format!("/mobile-batches/{}", Uuid::new_v4()),
            Some(body.to_string()),
            Some("east-switch-test-token"),
        )
        .await;
    assert!(s.is_success(), "{v}");
    v
}

#[tokio::test]
async fn serving_network_is_bound_to_tariff_and_each_spend_receipt_to_one_record() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (_, sub) = c.mobile_subscription().await;
    let (s,v) = c.call("PUT",&format!("/mobile-mappings/{}",Uuid::new_v4()),Some(json!({
        "source":"switch-east","rating_group":101,"unit":"bytes","kind":"data","from":"2026-11-05"}))).await;
    assert!(s.is_success(), "{v}");
    let control = Uuid::new_v4();
    let record = Uuid::new_v4();
    let mut proof = json!({"id":Uuid::new_v4(),"control_id":control,"spent_net_cents":5_050,
        "warning":Uuid::new_v4(),"cutoff_notice":Uuid::new_v4(),
        "continuation":{"receipt":Uuid::new_v4(),"through_net_cents":6_000}});
    let held = import(&c, &sub, record, &proof).await;
    assert_eq!(held["rows"][0]["reason"], "roaming.network-proof", "{held}");
    let path = "/mobile/roaming-controls";
    let book = "example-mobile@2026-11";
    let mut commission = json!({"id":control,"source":"switch-east","valid_from":"2026-11-05","valid_through":"2026-11-12",
        "book":book,"book_hash":"outdated","plan":"smart-25",
        "tests":{"alert":Uuid::new_v4(),"cutoff":Uuid::new_v4(),"continuation":Uuid::new_v4()}});
    assert_eq!(c.call("POST", path, Some(commission.clone())).await.0, 422);
    commission["book_hash"] = json!(c.billd_state.books.get(book).unwrap().hash());
    assert_eq!(
        c.raw(
            "POST",
            path,
            Some(commission.to_string()),
            Some("east-switch-test-token")
        )
        .await
        .0,
        403
    );
    for _ in 0..2 {
        let (s, v) = c.call("POST", path, Some(commission.clone())).await;
        assert_eq!(s, 200, "{v}");
    }
    let id = held["rows"][0]["id"].as_str().unwrap();
    let (s, v) = c
        .call("POST", &format!("/mobile-holds/{id}/retry"), None)
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["status"], "accepted");
    let accepted_again = import(&c, &sub, record, &proof).await;
    assert_eq!(accepted_again["rows"][0]["status"], "duplicate");
    assert_eq!(
        import(&c, &sub, Uuid::new_v4(), &proof).await["rows"][0]["reason"],
        "roaming.receipt-conflict"
    );
    proof["id"] = json!(Uuid::new_v4());
    proof["continuation"] = Value::Null;
    assert_eq!(
        import(&c, &sub, Uuid::new_v4(), &proof).await["rows"][0]["reason"],
        "roaming.spend-limit"
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mobile_roaming_spend_receipts")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    for table in ["mobile_roaming_controls", "mobile_roaming_spend_receipts"] {
        let mutable: bool = sqlx::query_scalar(
            "SELECT has_table_privilege(current_user,$1,'UPDATE,DELETE,TRUNCATE')",
        )
        .bind(table)
        .fetch_one(&c.pool)
        .await
        .unwrap();
        assert!(!mutable);
    }
    c.finish().await;
}

#[tokio::test]
async fn the_same_french_destination_is_capped_from_home_and_included_when_roaming() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (account, sub) = c.mobile_subscription().await;
    let (s,v) = c.call("PUT",&format!("/mobile-mappings/{}",Uuid::new_v4()),Some(json!({
        "source":"switch-east","rating_group":102,"unit":"seconds","kind":"calls-de","from":"2026-11-05"}))).await;
    assert!(s.is_success(), "{v}");
    for (serving, expected_zone, expected_kind) in [
        ("DE", "intra-eu", "calls-eu"),
        ("FR", "regulated-roaming", "calls-de"),
    ] {
        let body = json!({"version":1,"records":[{"id":Uuid::new_v4(),"subscription":sub,
            "service_date":"2026-11-05","unit":"seconds","quantity":61,
            "containers":[{"rating_group":102,"quantity":61}],
            "network":{"serving_country":serving,"destination_country":"FR","access":"terrestrial","communication":"ordinary-outbound"}}]});
        let (s, v) = c
            .raw(
                "PUT",
                &format!("/mobile-batches/{}", Uuid::new_v4()),
                Some(body.to_string()),
                Some("east-switch-test-token"),
            )
            .await;
        assert!(s.is_success(), "{v}");
        assert_eq!(v["rows"][0]["status"], "accepted");
        let id = v["rows"][0]["id"].as_str().unwrap();
        let (s, decision) = c
            .call("GET", &format!("/mobile-measurements/{id}"), None)
            .await;
        assert!(s.is_success(), "{decision}");
        assert_eq!(decision["zone"], expected_zone);
        assert_eq!(decision["kind"], expected_kind);
    }
    c.set_today(date!(2026 - 12 - 01)).await;
    let (s, bills) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    assert!(s.is_success(), "{bills}");
    let charged = bills
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|bill| bill["content"]["totals"]["lines"].as_array().unwrap())
        .filter(|l| l["amount"] == "0.19")
        .count();
    assert_eq!(charged, 1, "{bills}");
    c.finish().await;
}
