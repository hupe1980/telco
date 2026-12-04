//! Exercise the first live import with the service runtime role.
mod common;
use contractd::migration::{apply, preflight, validate_live};
use serde_json::{Value, json};
use time::macros::date;

const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn example() -> Value {
    serde_json::from_str(include_str!("../../../samples/migration/package.json")).unwrap()
}

#[test]
fn missing_legal_terms_or_foreign_mandates_block_preflight() {
    let mut p = example();
    assert!(validate_live(&p).is_ok());
    p["accounts"][0]["live"]["mandate"] = json!("unknown");
    assert!(validate_live(&p).is_err());
    let mut p = example();
    p["contracts"][0]["live"]
        .as_object_mut()
        .unwrap()
        .remove("initial_months");
    assert!(validate_live(&p).is_err());
    let mut p = example();
    p["subscriptions"][0]["live"]["state"] = json!("ordered");
    assert!(validate_live(&p).is_err());
}

#[tokio::test]
async fn preflight_checks_the_target_and_payment_details_without_writing() {
    let on = date!(2027 - 01 - 01);
    let Some(c) = common::ctx(on).await else {
        return;
    };
    let mut p = example();
    preflight(&c.pool, &c.state.issuer, on, &p, DIGEST)
        .await
        .unwrap();
    p["accounts"][0]["live"]["iban"] = json!("DE00111222333");
    assert!(
        preflight(&c.pool, &c.state.issuer, on, &p, DIGEST)
            .await
            .is_err()
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    c.signup().await;
    assert!(
        preflight(&c.pool, &c.state.issuer, on, &example(), DIGEST)
            .await
            .is_err()
    );
    c.finish().await;
}

#[tokio::test]
async fn concurrent_initial_import_restores_the_source_dates_mandate_and_identities_once() {
    let on = date!(2027 - 01 - 01);
    let Some(c) = common::ctx(on).await else {
        return;
    };
    let mut p = example();
    let first = &mut p["subscriptions"][0]["input"]["slices"][0];
    first["to"] = json!("2026-12-05");
    let second =
        json!({"from":"2026-12-05","plan":"glasfaser-2000","book_version":"example-fibre@2026-11"});
    p["subscriptions"][0]["input"]["slices"]
        .as_array_mut()
        .unwrap()
        .push(second);
    p["contracts"][0]["live"]["summary_before_conclusion"] = json!(false);
    p["contracts"][0]["live"]["approved_on"] = json!("2026-09-30");
    let (left, right) = tokio::join!(
        apply(&c.pool, &c.state.issuer, on, &p, DIGEST),
        apply(&c.pool, &c.state.issuer, on, &p, DIGEST)
    );
    let mapping = left.unwrap();
    assert_eq!(mapping, right.unwrap());
    let data = contractd::store::subscription_view(&c.pool, mapping.subscriptions["demo-line"])
        .await
        .unwrap();
    assert_eq!(data.subscription.active_from, Some(date!(2026 - 10 - 01)));
    assert_eq!(data.subscription.state, "active");
    assert_eq!(data.plans.len(), 2);
    assert_eq!(data.plans[1].from_on, date!(2026 - 12 - 05));
    let (sequence,reference,iban):(String,String,String)=sqlx::query_as("SELECT m.sequence,m.reference,a.iban FROM migration_mandates m JOIN billing_accounts a ON a.id=m.account AND a.mandate_reference=m.reference WHERE a.id=$1")
        .bind(mapping.accounts["K-017"]).fetch_one(&c.pool).await.unwrap();
    assert_eq!(
        (sequence.as_str(), reference.as_str(), iban.as_str()),
        ("RCUR", "DEMO-MANDATE-017", "DE89370400440532013000")
    );
    let (approved, start): (time::Date, time::Date) =
        sqlx::query_as("SELECT approved_on,start_on FROM contracts WHERE id=$1")
            .bind(mapping.contracts["V-017"])
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(
        (approved, start),
        (date!(2026 - 09 - 30), date!(2026 - 10 - 01))
    );
    let events: Vec<Value> = sqlx::query_scalar("SELECT data FROM events ORDER BY seq")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    // Eight facts, and the contract's product-lifecycle@1 created and active.
    assert_eq!(events.len(), 10);
    let actors: Vec<String> = sqlx::query_scalar("SELECT DISTINCT actor FROM facts")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    assert_eq!(actors, ["migration"]);
    for event in events {
        assert!(!event.to_string().contains(&iban));
        assert!(!event.to_string().contains(&reference));
    }
    p["accounts"][0]["live"]["payment_terms_days"] = json!(10);
    assert!(
        apply(&c.pool, &c.state.issuer, on, &p, DIGEST)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM migration_receipts")
            .execute(&c.pool)
            .await
            .is_err()
    );
    c.finish().await;
}

#[tokio::test]
async fn failure_after_account_creation_rolls_back_records_facts_and_receipt() {
    let on = date!(2027 - 01 - 01);
    let Some(c) = common::ctx(on).await else {
        return;
    };
    let p = example();
    sqlx::query("REVOKE INSERT ON contracts FROM contractd_app")
        .execute(&c.owner)
        .await
        .unwrap();
    assert!(
        apply(&c.pool, &c.state.issuer, on, &p, DIGEST)
            .await
            .is_err()
    );
    let rows:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM customers),(SELECT count(*) FROM events),(SELECT count(*) FROM migration_receipts)").fetch_one(&c.pool).await.unwrap();
    assert_eq!(rows, (0, 0, 0));
    sqlx::query("GRANT INSERT ON contracts TO contractd_app")
        .execute(&c.owner)
        .await
        .unwrap();
    apply(&c.pool, &c.state.issuer, on, &p, DIGEST)
        .await
        .unwrap();
    c.finish().await;
}
