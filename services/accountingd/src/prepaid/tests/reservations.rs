//! Financial invariants shared by network reservations and offline wallet movements.
use super::*;
use crate::prepaid::online::{Budget, Posting, budget, post};

struct Session {
    account: Uuid,
    subscription: Uuid,
    id: Uuid,
}

impl Session {
    fn new(account: Uuid, subscription: Uuid) -> Self {
        Self {
            account,
            subscription,
            id: Uuid::now_v7(),
        }
    }
    async fn post(
        &self,
        s: &App,
        sequence: i64,
        settle: i64,
        reserve: i64,
    ) -> Result<Value, Problem> {
        Ok(post(
            State(s.clone()),
            operator(),
            Body(Posting {
                account: self.account,
                subscription: self.subscription,
                session: self.id,
                sequence,
                month: MONTH,
                settle_cents: settle,
                covered_cents: 0,
                reserve_cents: reserve,
                grant: reserve > 0,
            }),
        )
        .await?
        .0)
    }
    async fn budget(&self, s: &App, settle: i64) -> Value {
        budget(
            State(s.clone()),
            Body(Budget {
                account: self.account,
                subscription: self.subscription,
                session: self.id,
                month: MONTH,
                settle_cents: settle,
                covered_cents: 0,
            }),
        )
        .await
        .unwrap()
        .0
    }
}

#[tokio::test]
async fn sessions_offline_charges_and_finance_share_one_budget() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 300).await;
    let rf = view(&s, account).await["rf"].as_str().unwrap().to_owned();
    let funding = receipt(&s, &rf, "online-shared", "10.00").await;
    let _ = topup(&s, account, &funding).await.unwrap();
    let a = Session::new(account, sub);
    let b = Session::new(account, sub);
    assert_eq!(a.budget(&s, 0).await["budget_cents"], 300);
    let (left, right) = tokio::join!(a.post(&s, 0, 0, 200), b.post(&s, 0, 0, 200));
    let (first, second, rejection) = match (left, right) {
        (Ok(_), Err(e)) => (&a, &b, e),
        (Err(e), Ok(_)) => (&b, &a, e),
        result => panic!("unexpected concurrent result: {result:?}"),
    };
    assert_eq!(rejection.code(), "prepaid.online-budget");
    assert_eq!(second.budget(&s, 0).await["budget_cents"], 100);
    let partial = second.post(&s, 0, 0, 100).await.unwrap();
    assert_eq!(partial["held_cents"], 100);
    let w = view(&s, account).await;
    assert_eq!(w["reserved_cents"], 300);
    assert_eq!(w["balance_cents"], 1000);
    assert_eq!(w["available_cents"], 700);
    conflicting_finance_commands(&s, account, funding).await;
    let offline = update(&s, account, sub, 1, 50).await.unwrap().0;
    assert_eq!(offline["absorbed_cents"], 50);
    assert_eq!(offline["funded_cents"], 0);
    let settled = first.post(&s, 1, 120, 0).await.unwrap();
    assert_eq!(settled["funded_cents"], 120);
    assert!(settled["journal"].as_str().unwrap().starts_with("PW-"));
    assert_eq!(first.post(&s, 1, 120, 0).await.unwrap(), settled);
    assert_eq!(
        first.post(&s, 1, 121, 0).await.unwrap_err().code(),
        "prepaid.online-conflict"
    );
    assert_eq!(first.budget(&s, 0).await["budget_cents"], 80);
    let late = first.post(&s, 2, 10, 0).await.unwrap();
    assert_eq!(late["funded_cents"], 0);
    assert_eq!(late["excess_cents"], 10);
    assert_eq!(
        second.post(&s, 1, 0, 0).await.unwrap()["journal"],
        Value::Null
    );
    assert_eq!(second.post(&s, 0, 0, 100).await.unwrap(), partial);
    assert_eq!(view(&s, account).await["available_cents"], 880);
    assert_eq!(
        journal_net(&s, LIABILITY).await,
        rust_decimal::Decimal::new(-880, 2)
    );
    assert_eq!(
        journal_net(&s, EXPOSURE).await,
        rust_decimal::Decimal::new(60, 2)
    );
    db.drop().await;
}

#[tokio::test]
async fn old_holds_protect_funds_across_months_and_can_only_be_settled() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 1000).await;
    let rf = view(&s, account).await["rf"].as_str().unwrap().to_owned();
    let id = receipt(&s, &rf, "online-rollover", "2.00").await;
    let _ = topup(&s, account, &id).await.unwrap();
    let session = Session::new(account, sub);
    session.post(&s, 0, 0, 200).await.unwrap();
    s.clock.set(date!(2026 - 12 - 01));
    let prior = session.budget(&s, 0).await;
    assert_eq!(prior["grant_allowed"], false);
    assert_eq!(prior["held_cents"], 200);
    let blocked = online::post(
        State(s.clone()),
        operator(),
        Body(Posting {
            session: session.id,
            account,
            subscription: sub,
            month: MONTH,
            sequence: 1,
            settle_cents: 0,
            covered_cents: 0,
            reserve_cents: 0,
            grant: true,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(blocked.code(), "prepaid.online-budget");
    let december = Budget {
        account,
        subscription: sub,
        session: Uuid::now_v7(),
        month: date!(2026 - 12 - 01),
        settle_cents: 0,
        covered_cents: 0,
    };
    assert_eq!(
        budget(State(s.clone()), Body(december)).await.unwrap().0["budget_cents"],
        0
    );
    // A late report contains 10 cents beyond its own grant. The other in-flight
    // grant in the wallet position still needs 105 cents of the original hold.
    let report = post(
        State(s.clone()),
        operator(),
        Body(Posting {
            session: session.id,
            account,
            subscription: sub,
            month: MONTH,
            sequence: 1,
            settle_cents: 105,
            covered_cents: 10,
            reserve_cents: 105,
            grant: false,
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(report["funded_cents"], 95);
    assert_eq!(report["excess_cents"], 10);
    assert_eq!(report["held_cents"], 105);
    assert_eq!(session.post(&s, 2, 0, 0).await.unwrap()["held_cents"], 0);
    let w = view(&s, account).await;
    assert_eq!(w["available_cents"], 105);
    assert_eq!(w["spent_cents"], 0);
    assert_eq!(w["reserved_cents"], 0);
    db.drop().await;
}

async fn conflicting_finance_commands(s: &App, account: Uuid, funding: String) {
    let error = set_cap(
        State(s.clone()),
        operator(),
        Body(ChangeLimit {
            id: Uuid::now_v7(),
            account,
            cap_cents: 299,
            reason: "Monatslimit".into(),
            date: DAY,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "prepaid.online-budget");
    let err = reverse(
        State(s.clone()),
        operator(),
        Body(Reversal {
            account,
            receipt: funding,
            reason: "Bestätigte Rücklastschrift".into(),
            date: DAY,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code(), "prepaid.online-budget");
}
