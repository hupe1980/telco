//! A fresh estate resumes its cutover before existing seal paths can spend a number.
mod common;
use billd::{
    billing::{self, Sealed},
    migration,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use time::macros::date;
use uuid::Uuid;

fn worked() -> telco::migration::Prepared {
    let package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/migration/package.json");
    telco::migration::prepare_cutover(&package).unwrap()
}

fn approval_for(source: &telco::migration::Prepared) -> Value {
    let register =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/migration/register.json");
    let control = telco::migration::reconcile_register(source, &register).unwrap();
    assert!(control.complete);
    json!({
        "format": "telco.cutover-approval.v2", "snapshot_digest": source.digest(),
        "register_digest": control.register_digest, "approved_by":"pilot"
    })
}

async fn projected(c: &common::Ctx) -> (Uuid, Uuid, Uuid) {
    let (_, account, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({"approved_on":"2026-10-01"})),
    )
    .await;
    let (status,sub)=c.call("POST",&format!("/contracts/{contract}/subscriptions"),Some(json!({
        "product":"demo-fibre","plan":"glasfaser-1000","book_version":"example-fibre@2026-11"
    }))).await;
    assert!(status.is_success(), "{sub}");
    let subscription = sub["id"].as_str().unwrap();
    let (status, result) = c
        .call(
            "POST",
            &format!("/subscriptions/{subscription}/activation"),
            Some(json!({"on":"2026-10-01"})),
        )
        .await;
    assert!(status.is_success(), "{result}");
    (
        account.parse().unwrap(),
        contract.parse().unwrap(),
        subscription.parse().unwrap(),
    )
}

#[tokio::test]
async fn sealing_waits_for_projection_and_resumes_the_legacy_number_and_cycle() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let source = worked();
    let books = &c.billd_state.books;
    let approval = approval_for(&source);
    migration::begin(&c.pool, books, source.package(), source.digest(), &approval)
        .await
        .unwrap();
    let (acct, contract, sub) = projected(&c).await;
    let accounts = BTreeMap::from([("K-017".into(), acct)]);
    let contracts = BTreeMap::from([("V-017".into(), contract)]);
    let subscriptions = BTreeMap::from([("demo-line".into(), sub)]);
    let period = "2027-01".parse().unwrap();
    let seal = |p| {
        billing::seal(
            &c.pool,
            books,
            &c.billd_state.issuer,
            acct,
            p,
            source.cutover_on(),
        )
    };
    assert!(matches!(
        seal(period).await.unwrap(),
        Sealed::Held("migration.seal-held")
    ));
    assert!(
        !migration::finish(
            &c.pool,
            source.package(),
            source.digest(),
            &accounts,
            &contracts,
            &BTreeMap::from([("demo-line".into(), Uuid::now_v7())]),
            source.previous()
        )
        .await
        .unwrap()
    );
    assert!(
        migration::begin(
            &c.pool,
            books,
            source.package(),
            source.digest(),
            &json!({"operator":"different"})
        )
        .await
        .is_err()
    );
    let finish = || {
        migration::finish(
            &c.pool,
            source.package(),
            source.digest(),
            &accounts,
            &contracts,
            &subscriptions,
            source.previous(),
        )
    };
    assert!(finish().await.unwrap());
    assert!(finish().await.unwrap());
    assert_eq!(
        billing::due_periods(&c.pool, acct, source.cutover_on())
            .await
            .unwrap(),
        vec![period]
    );
    assert!(matches!(
        seal(period.previous()).await.unwrap(),
        Sealed::Held("migration.seal-held")
    ));
    rejects_repriced_running_registry(&c, &source, acct).await;
    let Sealed::Bill { number, id, .. } = seal(period).await.unwrap() else {
        panic!("expected first live invoice")
    };
    assert_eq!(number, "RE-2027-000280");
    let row = billing::bill(&c.pool, id).await.unwrap();
    assert_eq!(row.gross.to_string(), "60.35");
    assert_eq!(
        row.content["charges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["kind"] == "correction")
            .count(),
        0
    );
    assert!(matches!(seal(period).await.unwrap(), Sealed::AlreadyBilled));
    let replay: Value = sqlx::query_scalar("SELECT facts FROM bill_replays WHERE bill_id=$1")
        .bind(id)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(replay["billed_previous"].as_array().unwrap().len(), 4);
    assert_eq!(replay["usage"].as_array().unwrap().len(), 1);
    c.finish().await;
}

#[tokio::test]
async fn a_number_rewind_or_different_installed_tariff_cannot_start_a_cutover() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let source = worked();
    let approval = approval_for(&source);
    let mut incomplete = approval.clone();
    incomplete
        .as_object_mut()
        .unwrap()
        .remove("register_digest");
    assert!(
        migration::begin(
            &c.pool,
            &c.billd_state.books,
            source.package(),
            source.digest(),
            &incomplete
        )
        .await
        .is_err()
    );
    let mut changed = source.package().clone();
    changed["tariffs"][0]["sha256"] = json!("wrong");
    assert!(
        migration::begin(
            &c.pool,
            &c.billd_state.books,
            &changed,
            source.digest(),
            &approval
        )
        .await
        .is_err()
    );
    sqlx::query("INSERT INTO number_series(series,last) VALUES('RE-2027',280)")
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(
        migration::begin(
            &c.pool,
            &c.billd_state.books,
            source.package(),
            source.digest(),
            &approval
        )
        .await
        .is_err()
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM migration_cutover")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    c.finish().await;
}

fn repriced(package: &Value) -> billd::books::Registry {
    let files = package["tariffs"][0]["files"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, text)| {
            (
                path.clone(),
                text.as_str()
                    .unwrap()
                    .replace("49.99", "59.00")
                    .into_bytes(),
            )
        })
        .collect::<Vec<_>>();
    billd::books::Registry::from_books([telco_core::compile(&files).unwrap()]).unwrap()
}

async fn rejects_repriced_running_registry(
    c: &common::Ctx,
    source: &telco::migration::Prepared,
    account: Uuid,
) {
    let repriced = repriced(source.package());
    let period = "2027-01".parse().unwrap();
    let refused = billing::open_bill(&c.pool, &repriced, account, period)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "bill.unknown-book");
    let sealed = billing::seal(
        &c.pool,
        &repriced,
        &c.billd_state.issuer,
        account,
        period,
        source.cutover_on(),
    )
    .await
    .unwrap();
    assert_eq!(sealed, Sealed::Held("bill.unknown-book"));
}
