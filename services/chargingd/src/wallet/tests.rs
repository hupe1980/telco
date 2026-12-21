use super::*;
use crate::SCHEMA;
use std::sync::Arc;
use telco_service::{
    clock::TestClock,
    testing::{TestDb, database},
};
use time::macros::date;

const DAY: Date = date!(2026 - 11 - 04);
const MONTH: Date = date!(2026 - 11 - 01);

async fn app(db: &TestDb) -> App {
    let (_, pool) = db.service(&SCHEMA).await;
    App::for_test(pool, Arc::new(TestClock::new(DAY)))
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
async fn topup(
    s: &App,
    account: Uuid,
    payment: &str,
    amount_cents: i64,
) -> Result<Json<Value>, Problem> {
    fund(
        State(s.clone()),
        operator(),
        Body(Funding {
            account,
            payment: payment.into(),
            amount_cents,
            date: DAY,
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
/// The rows of a balance add up to it, and to what each month was paid.
async fn adds_up(s: &App, account: Uuid) {
    let (rows, balance, spent, charged): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COALESCE(sum(delta_cents),0)::bigint FROM prepaid_movements WHERE account=$1),
                available_cents,
                (SELECT COALESCE(sum(spent_cents),0)::bigint FROM prepaid_months WHERE account=$1),
                (SELECT COALESCE(-sum(delta_cents),0)::bigint FROM prepaid_movements
                 WHERE account=$1 AND kind IN ('charge','online'))
         FROM prepaid_wallets WHERE account=$1",
    )
    .bind(account)
    .fetch_one(&s.pool)
    .await
    .unwrap();
    assert_eq!(rows, balance);
    assert_eq!(spent, charged);
}

#[tokio::test]
async fn monthly_cap_revisions_and_funding_add_up() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 500).await;
    let other = Uuid::now_v7();
    open(&s, other, &[Uuid::now_v7()], 0).await;
    assert_eq!(
        topup(&s, other, "", 2000).await.unwrap_err().code(),
        "prepaid.invalid"
    );
    let (a, b) = tokio::join!(
        topup(&s, account, "payment-1", 2000),
        topup(&s, account, "payment-1", 2000)
    );
    assert_eq!(a.unwrap().0, b.unwrap().0);
    // One payment funds one balance, with one amount.
    for (wallet, cents) in [(other, 2000), (account, 2001)] {
        let taken = topup(&s, wallet, "payment-1", cents).await.unwrap_err();
        assert_eq!(taken.code(), "prepaid.conflict");
    }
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
    adds_up(&s, account).await;
    assert_eq!(
        update(&s, account, sub, 5, 490).await.unwrap().0,
        json!({"funded_cents":490,"absorbed_cents":0})
    );
    adds_up(&s, account).await;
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
    let _ = topup(&s, account, "shared-funds", 100).await.unwrap();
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
        payment: "shared-funds".into(),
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
    let _ = topup(&s, account, "extra", 200).await.unwrap();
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
    adds_up(&s, account).await;
    db.drop().await;
}

#[tokio::test]
async fn cap_history_and_late_usage_survive_the_month_boundary() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 500).await;
    let _ = topup(&s, account, "first", 2000).await.unwrap();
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
    let _ = topup(&s, account, "additional", 100).await.unwrap();
    assert_eq!(view(&s, account).await["restriction"]["reason"], "cap");
    let next = date!(2026 - 12 - 01);
    let _ = crate::set_clock(State(s.clone()), Body(crate::ClockCmd { today: next }))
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
async fn finished_months_wait_until_billd_has_taken_them_over() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 500).await;
    let list = || async { json!(settlements(State(s.clone())).await.unwrap().0) };
    let ack = |account, cents| {
        settled(
            State(s.clone()),
            Id(account),
            Body(Settled {
                month: date!(2026 - 11 - 01),
                cents,
            }),
        )
    };
    let _ = topup(&s, account, "payment", 2000).await.unwrap();
    // The operator bears what exceeds the limit; the balance never paid it.
    let _ = update(&s, account, sub, 1, 560).await.unwrap();
    assert_eq!(list().await, json!([]), "the month still runs");
    s.clock.set(date!(2026 - 12 - 01));
    let row = |cents: i64| json!([{"account":account,"month":"2026-11-01","cents":cents}]);
    assert_eq!(list().await, row(500));
    ack(account, 500).await.unwrap();
    assert_eq!(list().await, json!([]));
    let _ = update(&s, account, sub, 2, 320).await.unwrap();
    assert_eq!(
        list().await,
        row(320),
        "a late rating brings the month back"
    );
    assert_eq!(
        ack(Uuid::now_v7(), 1).await.unwrap_err().code(),
        "prepaid.not-found"
    );
    db.drop().await;
}

mod reservations;
