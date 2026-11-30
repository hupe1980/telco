use super::*;
use crate::{SCHEMA, ledger};
use std::sync::Arc;
use telco_service::{clock::TestClock, testing::database};
use time::macros::date;
use uuid::Uuid;

#[tokio::test]
async fn outage_receipt_survives_lost_journal_acknowledgement_and_concurrent_retries() {
    let Some(db) = database().await else { return };
    let (owner, pool) = db.service(&SCHEMA).await;
    let id = "test.compensation/books";
    ledger::setup(&db.url("accountingd_owner"), "accountingd_app", id)
        .await
        .unwrap();
    let journal = Arc::new(ledger::open(&db.url("accountingd_app"), id).await.unwrap());
    let approved_on = date!(2026 - 11 - 08);
    let app = App {
        pool,
        journal: journal.clone(),
        clock: Arc::new(TestClock::new(approved_on)),
        iban: String::new(),
        datev: None,
        close_peer: None,
    };
    let award = CompensationAward {
        id: Uuid::now_v7(),
        account: Uuid::now_v7(),
        subscription: Uuid::now_v7(),
        rule: OUTAGE.rule.into(),
        amount: telco_core::Decimal::new(2000, 2),
        approved_on,
    };
    let post = |a: CompensationAward| issue(State(app.clone()), Extension(OUTAGE), Body(a));
    let read = || receipt(State(app.clone()), Extension(OUTAGE), Id(award.id));
    // Let the journal commit but prevent the outbox from acknowledging its entry.
    sqlx::raw_sql(
        "CREATE FUNCTION lose_ack() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE EXCEPTION 'lost acknowledgement'; END $$;
         CREATE TRIGGER lose_ack BEFORE UPDATE ON postings
         FOR EACH STATEMENT EXECUTE FUNCTION lose_ack()",
    )
    .execute(&owner)
    .await
    .unwrap();
    assert!(post(award.clone()).await.is_err());
    assert_eq!(read().await.unwrap_err().code(), "not-found");
    assert_eq!(
        ledger::balance(&journal, award.account).await.unwrap(),
        -award.amount
    );
    for changed in [
        CompensationAward {
            account: Uuid::now_v7(),
            ..award.clone()
        },
        CompensationAward {
            amount: telco_core::Decimal::ONE,
            ..award.clone()
        },
    ] {
        assert_eq!(
            post(changed).await.unwrap_err().code(),
            "outage.credit-conflict"
        );
    }
    sqlx::query("DROP TRIGGER lose_ack ON postings")
        .execute(&owner)
        .await
        .unwrap();
    let (first, second) = tokio::join!(post(award.clone()), post(award.clone()));
    assert_eq!(first.unwrap(), StatusCode::NO_CONTENT);
    assert_eq!(second.unwrap(), StatusCode::NO_CONTENT);
    let receipt = read().await.unwrap().0;
    assert_eq!(receipt.award, award);
    let entry = journal
        .entry(receipt.reference.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(entry.parts().booking_date, approved_on);
    assert_eq!(entry.parts().postings.len(), 2);
    assert_eq!(
        ledger::balance(&journal, award.account).await.unwrap(),
        -award.amount
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM postings")
        .fetch_one(&owner)
        .await
        .unwrap();
    assert_eq!(count, 1);
    journal.audit().await.unwrap();
    db.drop().await;
}
