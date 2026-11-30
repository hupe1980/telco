use super::*;
use crate::{SCHEMA, import, ledger};
use doubleentry::prelude::{BalanceQuery, EUR};
use std::sync::Arc;
use telco_service::{
    clock::TestClock,
    testing::{TestDb, database},
};
use time::macros::date;

const DAY: Date = date!(2026 - 11 - 04);
const MONTH: Date = date!(2026 - 11 - 01);
const SAMPLE: &str = include_str!("../../../../samples/bank/payment-camt053.xml");

async fn app(db: &TestDb) -> App {
    let (_, pool) = db.service(&SCHEMA).await;
    ledger::setup(
        &db.url("accountingd_owner"),
        "accountingd_app",
        "test.prepaid",
    )
    .await
    .unwrap();
    App {
        datev: None,
        close_peer: None,
        pool,
        journal: Arc::new(
            ledger::open(&db.url("accountingd_app"), "test.prepaid")
                .await
                .unwrap(),
        ),
        iban: "DE02120300000000202051".into(),
        clock: Arc::new(TestClock::new(DAY)),
    }
}
fn operator() -> Extension<Caller> {
    Extension(Caller::development())
}
async fn open(s: &App, account: Uuid, subscriptions: &[Uuid], cap: i64) {
    let _ = enroll(
        State(s.clone()),
        Body(Enrollment {
            account,
            subscriptions: subscriptions.to_vec(),
            cap_cents: cap,
            date: DAY,
        }),
    )
    .await
    .unwrap();
}
async fn view(s: &App, account: Uuid) -> Value {
    get(State(s.clone()), operator(), Id(account))
        .await
        .unwrap()
        .0
}
async fn receipt(s: &App, rf: &str, bank_ref: &str, amount: &str) -> String {
    let camt = SAMPLE
        .replace("DEMO-BANK-001", bank_ref)
        .replace("RF69RE2026000001", rf)
        .replace("20.00", amount);
    let _ = import(State(s.clone()), operator(), Ok(camt.into()))
        .await
        .unwrap();
    sqlx::query_scalar("SELECT id FROM receipts WHERE bank_ref=$1")
        .bind(bank_ref)
        .fetch_one(&s.pool)
        .await
        .unwrap()
}
async fn topup(s: &App, account: Uuid, id: &str) -> Result<Json<Value>, Problem> {
    fund(
        State(s.clone()),
        operator(),
        Body(Funding {
            account,
            receipt: id.into(),
        }),
    )
    .await
}
async fn update(
    s: &App,
    account: Uuid,
    subscription: Uuid,
    revision: i64,
    rated_cents: i64,
) -> Result<Json<Value>, Problem> {
    charge(
        State(s.clone()),
        operator(),
        Body(Charge {
            account,
            subscription,
            revision,
            rated_cents,
            month: MONTH,
            date: s.today(),
            evidence: Uuid::from_u128(
                subscription.as_u128() ^ (u128::from(revision.unsigned_abs()) << 64),
            ),
        }),
    )
    .await
}
async fn journal_net(s: &App, path: &str) -> rust_decimal::Decimal {
    s.journal
        .balance(path, EUR, &BalanceQuery::all())
        .await
        .unwrap()
        .net()
        .to_string()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn monthly_cap_revisions_and_funding_reconcile_to_actual_journal() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 500).await;
    let rf = view(&s, account).await["rf"].as_str().unwrap().to_owned();
    let id = receipt(&s, &rf, "test-first", "20.00").await;
    let other = Uuid::now_v7();
    open(&s, other, &[Uuid::now_v7()], 0).await;
    assert_eq!(
        topup(&s, other, &id).await.unwrap_err().code(),
        "prepaid.conflict"
    );
    let (a, b) = tokio::join!(topup(&s, account, &id), topup(&s, account, &id));
    assert_eq!(a.unwrap().0, b.unwrap().0);
    assert_eq!(
        update(&s, account, sub, 1, 0).await.unwrap().0["funded_cents"],
        0
    );
    assert_eq!(
        update(&s, account, sub, 2, 320).await.unwrap().0["funded_cents"],
        320
    );
    assert_eq!(
        update(&s, account, sub, 3, 500).await.unwrap().0["funded_cents"],
        500
    );
    let excess = update(&s, account, sub, 4, 560).await.unwrap().0;
    assert_eq!(excess, json!({"funded_cents":500,"absorbed_cents":60}));
    assert_eq!(update(&s, account, sub, 4, 560).await.unwrap().0, excess);
    assert!(update(&s, account, sub, 4, 561).await.is_err());
    assert!(update(&s, account, sub, 6, 600).await.is_err());
    let statement = view(&s, account).await;
    assert_eq!(statement["available_cents"], 1500);
    assert_eq!(statement["restriction"]["reason"], "cap");
    assert_eq!(
        journal_net(&s, LIABILITY).await,
        rust_decimal::Decimal::new(-1500, 2)
    );
    assert_eq!(
        journal_net(&s, EXPOSURE).await,
        rust_decimal::Decimal::new(60, 2)
    );
    assert_eq!(
        update(&s, account, sub, 5, 490).await.unwrap().0,
        json!({"funded_cents":490,"absorbed_cents":0})
    );
    assert_eq!(
        journal_net(&s, LIABILITY).await,
        rust_decimal::Decimal::new(-1510, 2)
    );
    let review = super::super::review(
        State(s.clone()),
        telco_service::extract::Params(super::super::ReviewPage { before: None }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(review["items"], json!([]));
    let mut caller = Caller::development();
    caller.role = Role::Customer(other);
    assert_eq!(
        get(State(s.clone()), Extension(caller), Id(account))
            .await
            .unwrap_err()
            .code(),
        "prepaid.not-found"
    );
    assert!(
        sqlx::query("DELETE FROM prepaid_movements")
            .execute(&s.pool)
            .await
            .is_err()
    );
    db.drop().await;
}

#[tokio::test]
async fn shared_funds_concurrent_and_chargeback_remains_frozen_after_topup() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let subs = [Uuid::now_v7(), Uuid::now_v7()];
    open(&s, account, &subs, 500).await;
    let rf = view(&s, account).await["rf"].as_str().unwrap().to_owned();
    let id = receipt(&s, &rf, "shared-funds", "1.00").await;
    let _ = topup(&s, account, &id).await.unwrap();
    let (a, b) = tokio::join!(
        update(&s, account, subs[0], 1, 80),
        update(&s, account, subs[1], 1, 80)
    );
    assert_eq!(
        a.unwrap().0["funded_cents"].as_i64().unwrap()
            + b.unwrap().0["funded_cents"].as_i64().unwrap(),
        100
    );
    let reversal = || Reversal {
        account,
        receipt: id.clone(),
        reason: "Rücklastschrift".into(),
        date: DAY,
    };
    for _ in 0..2 {
        assert_eq!(
            reverse(State(s.clone()), operator(), Body(reversal()))
                .await
                .unwrap()
                .0["shortfall_cents"],
            100
        );
    }
    let more = receipt(&s, &rf, "extra", "2.00").await;
    let _ = topup(&s, account, &more).await.unwrap();
    let update = update(&s, account, subs[0], 2, 81).await.unwrap().0;
    let held = view(&s, account).await;
    assert!(update["absorbed_cents"].as_i64().unwrap() > 0);
    assert_eq!(held["available_cents"], 200);
    assert_eq!(held["shortfall_cents"], 100);
    assert_eq!(held["restriction"]["reason"], "shortfall");
    let mut customer = Caller::development();
    customer.role = Role::Customer(account);
    let statement = get(State(s.clone()), Extension(customer), Id(account))
        .await
        .unwrap()
        .0;
    assert!(statement.get("shortfall_review").is_none());
    let charge = &statement["movements"][0];
    assert_eq!(charge["service_month"], "2026-11-01");
    assert!(charge["exposure_cents"].as_i64().unwrap() > 0);
    assert!(charge.get("input").is_none());
    assert!(charge.get("actor").is_none());
    let review: Uuid = held["shortfall_review"].as_str().unwrap().parse().unwrap();
    let decision = |id| {
        Body(Resolution {
            account,
            id,
            shortfall_cents: 100,
            date: DAY,
            reason: "Bankrückgabe geprüft, Verlust bestätigt.".into(),
        })
    };
    assert_eq!(
        resolve(State(s.clone()), operator(), decision(Uuid::now_v7()))
            .await
            .unwrap_err()
            .code(),
        "prepaid.conflict"
    );
    for _ in 0..2 {
        assert_eq!(
            resolve(State(s.clone()), operator(), decision(review))
                .await
                .unwrap()
                .0["resolved_cents"],
            100
        );
    }
    let cleared = view(&s, account).await;
    assert_eq!(cleared["available_cents"], 200);
    assert_eq!(cleared["shortfall_cents"], 0);
    assert!(cleared["shortfall_review"].is_null());
    assert_eq!(cleared["restriction"]["action"], "release");
    assert_eq!(
        journal_net(&s, "Expenses:PrepaidChargeback").await,
        rust_decimal::Decimal::ONE
    );
    db.drop().await;
}

#[tokio::test]
async fn cap_history_and_late_usage_survive_the_month_boundary() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 500).await;
    let rf = view(&s, account).await["rf"].as_str().unwrap().to_owned();
    let first = receipt(&s, &rf, "first", "20.00").await;
    let _ = topup(&s, account, &first).await.unwrap();
    let amendment = Uuid::now_v7();
    let amend = || {
        Body(ChangeLimit {
            id: amendment,
            account,
            cap_cents: 200,
            reason: "Kundenauftrag".into(),
            date: DAY,
        })
    };
    for _ in 0..2 {
        let _ = set_cap(State(s.clone()), operator(), amend())
            .await
            .unwrap();
    }
    assert_eq!(
        update(&s, account, sub, 1, 201).await.unwrap().0,
        json!({"funded_cents":200,"absorbed_cents":1})
    );
    let extra = receipt(&s, &rf, "additional", "1.00").await;
    let _ = topup(&s, account, &extra).await.unwrap();
    assert_eq!(view(&s, account).await["restriction"]["reason"], "cap");
    let next = date!(2026 - 12 - 01);
    let _ = crate::set_clock(State(s.clone()), Body(crate::SetClock { today: next }))
        .await
        .unwrap();
    let statement = view(&s, account).await;
    assert_eq!(statement["business_date"], "2026-12-01");
    assert_eq!(statement["spent_cents"], 0);
    assert!(statement["last_rated_at"].is_string());
    assert_ne!(statement["last_processed_at"], statement["last_rated_at"]);
    assert_eq!(statement["restriction"]["action"], "release");
    assert_eq!(
        update(&s, account, sub, 2, 222).await.unwrap().0,
        json!({"funded_cents":200,"absorbed_cents":22})
    );
    assert_eq!(view(&s, account).await["available_cents"], 1900);
    db.drop().await;
}

#[tokio::test]
async fn an_unknown_reference_cannot_be_claimed_by_subsequent_enrollment() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let future_reference = telco_core::document::rf_reference("PW1").unwrap();
    let unknown = receipt(&s, &future_reference, "before-enrollment", "20.00").await;
    open(&s, account, &[Uuid::now_v7()], 500).await;
    assert_eq!(view(&s, account).await["rf"], future_reference);
    assert_eq!(
        topup(&s, account, &unknown).await.unwrap_err().code(),
        "prepaid.conflict"
    );
    let invoice = Uuid::now_v7();
    let invoice_rf = telco_core::document::rf_reference("RE-2026-000001").unwrap();
    sqlx::query("INSERT INTO documents(id,account,number,gross,rf,booking) VALUES($1,$2,'RE-2026-000001',20,$3,'{}')").bind(invoice).bind(account).bind(&invoice_rf).execute(&s.pool).await.unwrap();
    let matched = receipt(&s, &invoice_rf, "invoice-payment", "20.00").await;
    assert_eq!(
        topup(&s, account, &matched).await.unwrap_err().code(),
        "prepaid.conflict"
    );
    assert_eq!(view(&s, account).await["available_cents"], 0);
    db.drop().await;
}

mod reservations;
