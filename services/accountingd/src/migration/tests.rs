use super::*;
use crate::{App, SCHEMA, import, locked, settlement};
use axum::{Extension, extract::State};
use std::sync::Arc;
use telco_service::{auth::Caller, extract::Id, testing::database};

fn package() -> Value {
    json!({
        "cutover_on":"2027-01-01",
        "open_items":[
            {"account":"A","id":"OP-A","amount":"33.00","dunning_level":2},
            {"account":"B","id":"OP-B","amount":"-8.00","dunning_level":0}
        ],
        "opening_balances":[
            {"account":"A","amount":"30.00","residual":"-3.00"},
            {"account":"B","amount":"-8.00","residual":"0.00"},
            {"account":"C","amount":"0.00","residual":"0.00"}
        ]
    })
}

async fn fixture(db: &telco_service::testing::TestDb) -> (PgPool, PgPool, Arc<ledger::Handle>) {
    let (owner, pool) = db.service(&SCHEMA).await;
    let id = "test.opening/books";
    ledger::setup(&db.url("accountingd_owner"), "accountingd_app", id)
        .await
        .unwrap();
    let journal = Arc::new(ledger::open(&db.url("accountingd_app"), id).await.unwrap());
    (owner, pool, journal)
}

#[tokio::test]
async fn opening_resumes_after_journal_commit_and_settles_legacy_item() {
    let Some(db) = database().await else { return };
    let (owner, pool, journal) = fixture(&db).await;
    let accounts: BTreeMap<String, Uuid> = ["A", "B", "C"]
        .into_iter()
        .map(|s| (s.to_owned(), Uuid::now_v7()))
        .collect();
    let digest = format!("sha256:{}", "f".repeat(64));
    preflight(&pool, &journal, &digest).await.unwrap();
    let p = package();
    let bad = json!({"cutover_on":"2027-01-01","opening_balances":[],"open_items":[]});
    assert!(
        apply(&pool, &journal, &bad, &accounts, &digest)
            .await
            .is_err()
    );
    // Fail only the acknowledgement after the first journal entry was recorded.
    sqlx::raw_sql("CREATE FUNCTION test_pause() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'paused'; END $$; CREATE TRIGGER pause_ack BEFORE UPDATE ON postings FOR EACH STATEMENT EXECUTE FUNCTION test_pause()").execute(&owner).await.unwrap();
    assert!(
        apply(&pool, &journal, &p, &accounts, &digest)
            .await
            .is_err()
    );
    assert_eq!(
        ledger::balance(&journal, accounts["A"]).await.unwrap(),
        Decimal::new(30, 0)
    );
    assert_eq!(locked(&pool).await.unwrap_err().code(), "migration.pending");
    assert!(
        sqlx::query("DELETE FROM migration_open_items")
            .execute(&pool)
            .await
            .is_err()
    );
    sqlx::query("DROP TRIGGER pause_ack ON postings")
        .execute(&owner)
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        apply(&pool, &journal, &p, &accounts, &digest),
        apply(&pool, &journal, &p, &accounts, &digest)
    );
    first.unwrap();
    second.unwrap();
    for (id, amount) in [("A", 30), ("B", -8), ("C", 0)] {
        assert_eq!(
            ledger::balance(&journal, accounts[id]).await.unwrap(),
            Decimal::new(amount, 0)
        );
    }
    let (id, rf, level):(Uuid,String,i16) = sqlx::query_as("SELECT d.id,d.rf,m.dunning_level FROM migration_open_items m JOIN documents d ON d.id=m.document WHERE m.source_id='OP-A'").fetch_one(&pool).await.unwrap();
    assert_eq!(level, 2);
    let app = App {
        datev: None,
        close_peer: None,
        clock: Arc::new(telco_service::clock::SystemClock),
        pool: pool.clone(),
        journal: journal.clone(),
        iban: "DE02120300000000202051".to_owned(),
    };
    let bank = include_str!("../../../../samples/bank/payment-camt053.xml")
        .replace("RF69RE2026000001", &rf)
        .replace("2026-11-04", "2027-01-04");
    let posted = import(
        State(app.clone()),
        Extension(Caller::development()),
        Ok(bank.into()),
    )
    .await
    .unwrap();
    assert_eq!(posted.matched, 1);
    assert_eq!(
        settlement(State(app), Id(id)).await.unwrap().0["open"],
        "13.00"
    );
    apply(&pool, &journal, &p, &accounts, &digest)
        .await
        .unwrap();
    assert_eq!(
        ledger::balance(&journal, accounts["A"]).await.unwrap(),
        Decimal::new(10, 0)
    );
    let other = format!("sha256:{}", "a".repeat(64));
    assert!(apply(&pool, &journal, &p, &accounts, &other).await.is_err());
    let mut remapped = accounts;
    remapped.insert("C".into(), Uuid::now_v7());
    assert!(
        apply(&pool, &journal, &p, &remapped, &digest)
            .await
            .is_err()
    );
    db.drop().await;
}

#[tokio::test]
async fn preflight_refuses_journal_activity_even_without_accounting_documents() {
    let Some(db) = database().await else { return };
    let (_owner, pool, journal) = fixture(&db).await;
    assert!(
        ledger::open(&db.url("accountingd_app"), "test.other/books")
            .await
            .is_err()
    );
    assert!(
        ledger::setup(
            &db.url("accountingd_owner"),
            "accountingd_app",
            "test.other/books"
        )
        .await
        .is_err()
    );
    let draft = Draft {
        key: "opening-existing".into(),
        reference: "OPEN-1".into(),
        kind: "opening-balance".into(),
        date: time::macros::date!(2026 - 11 - 01),
        sha256: String::new(),
        postings: vec![
            Posting {
                account: "Assets:Bank".into(),
                side: Leg::Debit,
                amount: "1.00".into(),
            },
            Posting {
                account: "Equity:OpeningBalances".into(),
                side: Leg::Credit,
                amount: "1.00".into(),
            },
        ],
    };
    ledger::post(&journal, &draft).await.unwrap();
    let digest = format!("sha256:{}", "a".repeat(64));
    assert!(preflight(&pool, &journal, &digest).await.is_err());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM migration_receipt")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    db.drop().await;
}
