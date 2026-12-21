//! Financial invariants shared by network reservations and offline wallet movements.
use super::*;
use crate::wallet::hold::{Promise, Use, budget, settle};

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
    fn using(&self, settle_cents: i64, covered_cents: i64) -> Use {
        Use {
            account: self.account,
            subscription: self.subscription,
            pool: self.id,
            month: MONTH,
            settle_cents,
            covered_cents,
        }
    }
    /// `(paid by the balance, borne by the operator)`
    async fn settle(
        &self,
        s: &App,
        sequence: i64,
        used: Use,
        reserve_cents: i64,
        grant: bool,
    ) -> Result<(i64, i64), Problem> {
        let mut tx = locked(s, self.account).await?;
        let promise = Promise {
            sequence,
            reserve_cents,
            grant,
            actor: "network",
        };
        let receipt = settle(&mut tx, s.today(), &used, promise).await?;
        tx.commit().await?;
        Ok((receipt.funded_cents, receipt.excess_cents))
    }
    async fn post(
        &self,
        s: &App,
        sequence: i64,
        used: i64,
        reserve: i64,
    ) -> Result<(i64, i64), Problem> {
        self.settle(s, sequence, self.using(used, 0), reserve, reserve > 0)
            .await
    }
    /// `(what the balance can promise, whether it may)`
    async fn budget(&self, s: &App) -> (i64, bool) {
        let mut c = s.pool.acquire().await.unwrap();
        let b = budget(&mut c, s.today(), &self.using(0, 0)).await.unwrap();
        (b.cents, b.grant_allowed)
    }
}

#[tokio::test]
async fn sessions_offline_charges_and_finance_share_one_budget() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 300).await;
    let _ = topup(&s, account, "online-shared", 1000).await.unwrap();
    let a = Session::new(account, sub);
    let b = Session::new(account, sub);
    assert_eq!(a.budget(&s).await, (300, true));
    let (left, right) = tokio::join!(a.post(&s, 0, 0, 200), b.post(&s, 0, 0, 200));
    let (first, second, rejection) = match (left, right) {
        (Ok(_), Err(e)) => (&a, &b, e),
        (Err(e), Ok(_)) => (&b, &a, e),
        result => panic!("unexpected concurrent result: {result:?}"),
    };
    assert_eq!(rejection.code(), "prepaid.online-budget");
    assert_eq!(second.budget(&s).await, (100, true));
    second.post(&s, 0, 0, 100).await.unwrap();
    let w = view(&s, account).await;
    assert_eq!(w["reserved_cents"], 300);
    assert_eq!(w["balance_cents"], 1000);
    assert_eq!(w["available_cents"], 700);
    conflicting_finance_commands(&s, account).await;
    let offline = update(&s, account, sub, 1, 50).await.unwrap().0;
    assert_eq!(offline["absorbed_cents"], 50);
    assert_eq!(offline["funded_cents"], 0);
    assert_eq!(first.post(&s, 1, 120, 0).await.unwrap(), (120, 0));
    assert_eq!(first.budget(&s).await, (80, true));
    // A report after the hold has gone is the operator's.
    assert_eq!(first.post(&s, 2, 10, 0).await.unwrap(), (0, 10));
    assert_eq!(second.post(&s, 1, 0, 0).await.unwrap(), (0, 0));
    assert_eq!(view(&s, account).await["available_cents"], 880);
    adds_up(&s, account).await;
    db.drop().await;
}

#[tokio::test]
async fn old_holds_protect_funds_across_months_and_can_only_be_settled() {
    let Some(db) = database().await else { return };
    let s = app(&db).await;
    let account = Uuid::now_v7();
    let sub = Uuid::now_v7();
    open(&s, account, &[sub], 1000).await;
    let _ = topup(&s, account, "online-rollover", 200).await.unwrap();
    let session = Session::new(account, sub);
    session.post(&s, 0, 0, 200).await.unwrap();
    s.clock.set(date!(2026 - 12 - 01));
    assert_eq!(session.budget(&s).await, (200, false));
    let blocked = session
        .settle(&s, 1, session.using(0, 0), 0, true)
        .await
        .unwrap_err();
    assert_eq!(blocked.code(), "prepaid.online-budget");
    let december = Use {
        pool: Uuid::now_v7(),
        month: date!(2026 - 12 - 01),
        ..session.using(0, 0)
    };
    let mut c = s.pool.acquire().await.unwrap();
    let next = budget(&mut c, s.today(), &december).await.unwrap();
    assert_eq!((next.cents, next.grant_allowed), (0, true));
    drop(c);
    // A late report contains 10 cents beyond its own grant. The other in-flight
    // grant in the wallet position still needs 105 cents of the original hold.
    let late = session.using(105, 10);
    assert_eq!(
        session.settle(&s, 1, late, 105, false).await.unwrap(),
        (95, 10)
    );
    assert_eq!(view(&s, account).await["reserved_cents"], 105);
    session.post(&s, 2, 0, 0).await.unwrap();
    let w = view(&s, account).await;
    assert_eq!(w["available_cents"], 105);
    assert_eq!(w["spent_cents"], 0);
    assert_eq!(w["reserved_cents"], 0);
    db.drop().await;
}

async fn conflicting_finance_commands(s: &App, account: Uuid) {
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
            payment: "online-shared".into(),
            reason: "Bestätigte Rücklastschrift".into(),
            date: DAY,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code(), "prepaid.online-budget");
}
