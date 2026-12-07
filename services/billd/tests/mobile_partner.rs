//! A split network session resolves to two scoped partner records and one sealed invoice.
mod common;

use rutmf::api::{Auth, Query, ReqwestTransport, tmf635::ProductUsageClient};
use serde_json::{Value, json};
use telco_service::auth::{Key, Keys, Role};
use time::macros::date;
use uuid::Uuid;

async fn map(c: &common::Ctx, group: u32) {
    let (s,v)=c.call("PUT",&format!("/mobile-mappings/{}",Uuid::now_v7()),Some(json!({"source":"switch-east","rating_group":group,"unit":"bytes","kind":"data","from":"2026-11-01"}))).await;
    assert!(s.is_success(), "{v}");
}

fn client(host: &str, key: &str) -> ProductUsageClient {
    ProductUsageClient::from_host(
        host,
        ReqwestTransport::builder()
            .auth(Auth::Bearer(key.to_owned()))
            .build()
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn split_session_survives_retry_and_scoped_partner_reconciliation() {
    let Some(c) = common::ctx(date!(2026 - 11 - 05)).await else {
        return;
    };
    let (account, sub) = c.mobile_subscription().await;
    let foreign = Uuid::now_v7();
    let keys = [
        (
            Role::UsageReader(account.parse().unwrap()),
            "partner-key-first",
        ),
        (
            Role::BillReader(account.parse().unwrap()),
            "bill-partner-key",
        ),
        (Role::UsageReader(foreign), "partner-key-other"),
    ]
    .map(|(role, key)| Key {
        name: key.to_owned(),
        role,
        secret: key.to_owned(),
        scope: telco_service::filter::Scope::ALL,
    });
    let app = billd::router(
        c.billd_state.clone(),
        Keys(std::sync::Arc::new(keys.into())),
        None,
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let first = client(&host, "partner-key-first");
    let other = client(&host, "partner-key-other");

    verify_distinct_grants(&host).await;
    map(&c, 101).await;
    let mut batch: Value =
        serde_json::from_str(include_str!("../../../samples/mobile/batch.json")).unwrap();
    batch["records"][0]["subscription"] = json!(sub);
    let path = format!("/mobile-batches/{}", Uuid::now_v7());
    let ingest = || {
        c.raw(
            "PUT",
            &path,
            Some(batch.to_string()),
            Some("east-switch-test-token"),
        )
    };
    let (s, v) = ingest().await;
    assert!(s.is_success(), "{v}");
    let q = Query::new().filter("product.id", &sub);
    let page = first.list_product_usages(&q).await.unwrap();
    assert_eq!(page.items.len(), 1);
    let (_, holds) = c.call("GET", "/mobile-holds", None).await;
    assert_eq!(holds["held_quantities"]["bytes"], "6250000000");
    assert_eq!(holds["received_records"], 1);
    let held = holds["holds"][0]["id"].as_str().unwrap();
    map(&c, 102).await;
    let (s, v) = c
        .call("POST", &format!("/mobile-holds/{held}/retry"), None)
        .await;
    assert!(s.is_success(), "{v}");
    assert!(ingest().await.0.is_success());
    let p1 = first
        .list_product_usages(&Query::new().limit(1))
        .await
        .unwrap();
    let p2 = first
        .list_product_usages(&Query::new().limit(1).offset(1))
        .await
        .unwrap();
    assert!(p1.partial);
    assert!(!p2.partial);
    let ids = [
        p1.items[0].id.as_deref().unwrap(),
        p2.items[0].id.as_deref().unwrap(),
    ];
    assert_ne!(ids[0], ids[1]);
    assert!(
        other
            .list_product_usages(&q)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let error = other.get_product_usage(ids[0], &q).await.unwrap_err();
    let absent = other
        .get_product_usage(&Uuid::nil().to_string(), &q)
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(reqwest::StatusCode::NOT_FOUND));
    assert_eq!(error.problem(), absent.problem());
    verify_rated_usage(&c, &account, &sub, held, ids, &first).await;
    late_and_excluded(&c, &batch, &account).await;
    server.abort();
    c.finish().await;
}

async fn verify_rated_usage(
    c: &common::Ctx,
    account: &str,
    sub: &str,
    held: &str,
    ids: [&str; 2],
    first: &ProductUsageClient,
) {
    c.set_today(date!(2026 - 12 - 01)).await;
    let mut sum = 0_u64;
    let mut bills = std::collections::BTreeSet::new();
    for id in ids {
        let item = first.get_product_usage(id, &Query::new()).await.unwrap();
        let wire = serde_json::to_string(&item).unwrap();
        for private in [
            "switch-east",
            "serving_country",
            "rating_group",
            "edc42b6d-65ee-4f22-aa3e-2382e44c6561",
        ] {
            assert!(!wire.contains(private));
        }
        assert_eq!(item.product.unwrap().id, sub);
        assert!(item.status.unwrap().is_rated());
        let fields = item.usage_characteristic.unwrap();
        let field = |key| {
            fields
                .iter()
                .find(|f| f.name.as_deref() == Some(key))
                .unwrap()
                .value
                .as_ref()
                .unwrap()
                .as_str()
                .unwrap()
        };
        sum += field("quantity").parse::<u64>().unwrap();
        assert_eq!(field("unit"), "bytes");
        bills.insert(field("customerBillId").to_owned());
    }
    let (s, decision) = c
        .call("GET", &format!("/mobile-measurements/{held}"), None)
        .await;
    assert!(s.is_success(), "{decision}");
    assert_eq!(decision["zone"], "domestic");
    assert_eq!(decision["kind"], "data");
    assert_eq!(decision["book_version"], "example-mobile@2026-11");
    assert!(decision["book_hash"].is_string());
    assert_eq!(sum, 26_000_000_000);
    assert_eq!(bills.len(), 1);
    let (s, bill) = c
        .call("GET", &format!("/bills/{}", bills.first().unwrap()), None)
        .await;
    assert!(s.is_success());
    assert_eq!(bill["billing_account_id"], account);
    let statement = &bill["content"]["document"]["data_volumes"][0];
    assert_eq!(statement["used_bytes"], "26000000000");
    assert_eq!(statement["agreed_bytes"], "25000000000");
    assert!(
        bill["content"]["totals"]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["amount"] == "2.00")
    );
}

async fn settle_late_usage(c: &common::Ctx, original: &Value) -> Value {
    let mut input = original.clone();
    input["records"][0]["id"] = json!(Uuid::now_v7());
    let submit = |body: &Value| {
        c.raw(
            "PUT",
            "/mobile-batches/4bd38bb8-eae8-48bb-bc99-7b52789d0385",
            Some(body.to_string()),
            Some("east-switch-test-token"),
        )
    };
    let (status, late) = submit(&input).await;
    assert!(status.is_success(), "{late}");
    for row in late["rows"].as_array().unwrap() {
        assert_eq!(row["reason"], "period-closed");
    }
    let late_id = late["rows"][0]["id"].as_str().unwrap();
    let settlement = json!({"outcome":"externally-settled","evidence":Uuid::now_v7()});
    let (status, result) = c
        .call(
            "PUT",
            &format!("/mobile-holds/{late_id}/disposition"),
            Some(settlement.clone()),
        )
        .await;
    assert_eq!(status, 200, "{result}");
    settlement
}

async fn late_and_excluded(c: &common::Ctx, original: &Value, account: &str) {
    let settlement = settle_late_usage(c, original).await;
    let mut input = original.clone();
    input["records"][0]["id"] = json!(Uuid::now_v7());
    input["records"][0]["service_date"] = json!("2026-12-01");
    input["records"][0]["containers"][0]["rating_group"] = json!(901);
    let (status, open) = c
        .raw(
            "PUT",
            &format!("/mobile-batches/{}", Uuid::now_v7()),
            Some(input.to_string()),
            Some("east-switch-test-token"),
        )
        .await;
    assert!(status.is_success(), "{open}");
    let held = open["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["status"] == "held")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let evidence = Uuid::now_v7();
    let decision = json!({"outcome":"invalid-source","evidence":evidence});
    let url = format!("/mobile-holds/{held}/disposition");
    c.set_today(date!(2027 - 01 - 01)).await;
    let (_, holds) = c
        .call("GET", &format!("/billing-accounts/{account}/holds"), None)
        .await;
    assert!(
        holds
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "mobile.usage-held"),
        "{holds}"
    );
    assert_eq!(c.call("PUT", &url, Some(settlement)).await.0, 422);
    let denied = c
        .raw(
            "PUT",
            &url,
            Some(decision.to_string()),
            Some("east-switch-test-token"),
        )
        .await;
    assert_eq!(denied.0, 403);
    for _ in 0..2 {
        let (status, v) = c.call("PUT", &url, Some(decision.clone())).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["status"], "excluded");
    }
    let (status, _) = c
        .call(
            "PUT",
            &url,
            Some(json!({"outcome":"confirmed-duplicate","evidence":evidence})),
        )
        .await;
    assert_eq!(status, 409);
    let (status, _) = c
        .call("POST", &format!("/mobile-holds/{held}/retry"), None)
        .await;
    assert_eq!(status, 409);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM mobile_dispositions WHERE evidence=$1")
            .bind(evidence)
            .fetch_one(&c.pool)
            .await
            .unwrap(),
        1
    );
    c.set_today(date!(2027 - 01 - 02)).await;
    let (_, bills) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    assert!(
        bills
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["period"] == "2027-01-01"),
        "{bills}"
    );
}

async fn verify_distinct_grants(host: &str) {
    let http = reqwest::Client::new();
    for (role, path) in [
        (
            "bill-partner-key",
            "/tmf-api/productUsageManagement/v5/productUsage",
        ),
        (
            "partner-key-first",
            "/tmf-api/customerBillManagement/v5/customerBill",
        ),
    ] {
        let response = http
            .get(format!("{host}{path}"))
            .bearer_auth(role)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
    }
}
